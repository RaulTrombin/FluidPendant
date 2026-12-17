//! Machine discovery: known machines → mDNS `_http._tcp` → /24 sweep.
//!
//! A host counts as FluidNC only if its telnet banner or `$I` reply contains
//! "FluidNC" (read-only probe; nothing else is sent). Results stream to the
//! app as they are found.

extern crate alloc;

use alloc::{boxed::Box, vec};
use core::{cell::Cell, future::Future, net::Ipv4Addr, pin::Pin};

use app::{
    Event,
    records::{KnownMachines, MachineAddr},
};
use defmt::info;
use embassy_futures::join::join_array;
use embassy_net::{
    Stack,
    tcp::TcpSocket,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Instant, with_timeout};
use embedded_io_async::Write;
use fluidnc_proto::line::{Line, classify};

use crate::EVENTS;

pub static DISCOVERY: Signal<CriticalSectionRawMutex, KnownMachines> = Signal::new();

// smoltcp sends at most one ARP request per second for the whole interface,
// so a TCP sweep of unknown hosts is ARP-bound: more parallel probes only time
// out. Four workers with a timeout covering ARP + a SYN retry.
const PARALLEL: usize = 2;
// Long enough for ARP + one SYN retransmit: the first SYN to a host not yet
// in the neighbour cache is dropped while ARP resolves (400 ms missed a real
// DLC32 that answers in ~125 ms once resolved).
const CONNECT_TIMEOUT: Duration = Duration::from_millis(3000);
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Connect to `ip:port` and identify. Returns the machine if it is FluidNC.
async fn probe(
    stack: Stack<'static>,
    ip: [u8; 4],
    port: u16,
    rx: &mut [u8],
    tx: &mut [u8],
    connect_timeout: Duration,
) -> Option<MachineAddr> {
    let mut sock = TcpSocket::new(stack, rx, tx);
    sock.set_timeout(Some(Duration::from_secs(2)));
    let ok = matches!(with_timeout(connect_timeout, sock.connect((Ipv4Addr::from(ip), port))).await, Ok(Ok(())));
    if !ok {
        sock.abort();
        return None;
    }
    let mut found: Option<MachineAddr> = None;
    let _ = sock.write_all(b"\n$I\n").await;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut line: heapless::String<160> = heapless::String::new();
    let mut buf = [0u8; 128];
    'outer: while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let n = match with_timeout(left, sock.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => break,
        };
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                match classify(&line) {
                    Line::Banner(bn) | Line::Ver(bn) => {
                        let m = found.get_or_insert_with(|| {
                            let mut a = MachineAddr::new(ip);
                            a.telnet_port = port;
                            a
                        });
                        m.version = fluidnc_proto::trunc(bn.version);
                        if !bn.name.is_empty() {
                            m.name = fluidnc_proto::trunc(bn.name);
                        }
                    }
                    Line::Msg { text, .. } if found.is_some() => {
                        if let (Some(m), Some(n)) = (found.as_mut(), text.trim().strip_prefix("Machine:")) {
                            if m.name.is_empty() {
                                m.name = fluidnc_proto::trunc(n.trim());
                            }
                        }
                    }
                    Line::Ok if found.is_some() => break 'outer,
                    _ => {}
                }
                line.clear();
            } else if b >= 0x20 && b < 0x7f {
                let _ = line.push(b as char);
            }
        }
    }
    sock.close();
    let _ = with_timeout(Duration::from_millis(200), sock.flush()).await;
    sock.abort();
    found
}

/// One-shot mDNS browse (legacy unicast: responders reply to our port).
async fn mdns_browse(stack: Stack<'static>, out: &mut heapless::Vec<[u8; 4], 16>) {
    let (mut rxm, mut txm) = ([PacketMetadata::EMPTY; 8], [PacketMetadata::EMPTY; 2]);
    let (mut rxb, mut txb) = ([0u8; 1536], [0u8; 64]);
    let mut sock = UdpSocket::new(stack, &mut rxm, &mut rxb, &mut txm, &mut txb);
    if sock.bind(0).is_err() {
        return;
    }
    // PTR _http._tcp.local, and A fluidnc.local (FluidNC's default hostname:
    // a real DLC32 on v4.1.1 answers the A query but advertises no service).
    // QU bit set; legacy unicast replies come back to our port.
    const Q_HTTP: &[u8] =
        b"\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x05_http\x04_tcp\x05local\x00\x00\x0c\x80\x01";
    const Q_HOST: &[u8] = b"\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07fluidnc\x05local\x00\x00\x01\x80\x01";
    // Several rounds: single multicast replies get lost at weak signal.
    for _ in 0..5 {
        let _ = sock.send_to(Q_HTTP, (Ipv4Addr::new(224, 0, 0, 251), 5353)).await;
        let _ = sock.send_to(Q_HOST, (Ipv4Addr::new(224, 0, 0, 251), 5353)).await;
        let deadline = Instant::now() + Duration::from_millis(900);
        let mut buf = [0u8; 512];
        while let Ok(Ok((_, from))) =
            with_timeout(deadline.saturating_duration_since(Instant::now()), sock.recv_from(&mut buf)).await
        {
            let embassy_net::IpAddress::Ipv4(a) = from.endpoint.addr;
            let ip = a.octets();
            if !out.contains(&ip) {
                let _ = out.push(ip);
            }
        }
    }
}

async fn port_open(stack: Stack<'static>, ip: [u8; 4], port: u16, rx: &mut [u8], tx: &mut [u8]) -> bool {
    let mut sock = TcpSocket::new(stack, rx, tx);
    let ok =
        matches!(with_timeout(Duration::from_millis(1000), sock.connect((Ipv4Addr::from(ip), port))).await, Ok(Ok(())));
    sock.abort();
    let _ = with_timeout(Duration::from_millis(100), sock.flush()).await;
    ok
}

async fn sweep_worker(
    stack: Stack<'static>,
    me: [u8; 4],
    seen: &heapless::Vec<[u8; 4], 32>,
    next: &Cell<u16>,
    done: &Cell<u16>,
    rx: &mut [u8],
    tx: &mut [u8],
) {
    loop {
        let h = next.get();
        if h > 254 {
            break;
        }
        next.set(h + 1);
        let ip = [me[0], me[1], me[2], h as u8];
        if ip != me && !seen.contains(&ip) {
            if let Some(m) = probe(stack, ip, 23, rx, tx, CONNECT_TIMEOUT).await {
                info!("discovery: FluidNC {} at {}.{}.{}.{}", m.version.as_str(), ip[0], ip[1], ip[2], ip[3]);
                EVENTS.send(Event::MachineFound(m)).await;
            }
        }
        let d = done.get() + 1;
        done.set(d);
        if d % 16 == 0 {
            let _ = EVENTS.try_send(Event::DiscoveryProgress { scanned: d, total: 254 });
        }
    }
}

#[embassy_executor::task]
pub async fn discovery_task(stack: Stack<'static>) {
    // 16 probe sockets' buffers from the heap.
    let bufs: &'static mut [u8] = Box::leak(vec![0u8; PARALLEL * (256 + 64)].into_boxed_slice());
    let mut known = KnownMachines::new();
    loop {
        // Every 30 s, a cheap HTTP-port connect marks known machines online or
        // offline in the list (never telnet: that would steal the one slot).
        match embassy_futures::select::select(DISCOVERY.wait(), embassy_time::Timer::after_secs(30)).await {
            embassy_futures::select::Either::First(k) => known = k,
            embassy_futures::select::Either::Second(()) => {
                if stack.config_v4().is_some() {
                    let (rx0, rest) = bufs.split_at_mut(256);
                    let (tx0, _) = rest.split_at_mut(64);
                    for k in known.list.iter() {
                        let online = Box::pin(port_open(stack, k.ip, k.http_port, rx0, tx0)).await;
                        let _ = EVENTS.try_send(Event::MachineProbe { ip: k.ip, online });
                    }
                }
                continue;
            }
        }
        let t0 = Instant::now();
        let Some(cfg) = stack.config_v4() else {
            EVENTS.send(Event::DiscoveryDone).await;
            continue;
        };
        let me = cfg.address.address().octets();
        let mut seen: heapless::Vec<[u8; 4], 32> = heapless::Vec::new();
        let found_any = Cell::new(false);
        let report = |m: MachineAddr| {
            found_any.set(true);
            async move {
                info!("discovery: FluidNC {} at {}.{}.{}.{}", m.version.as_str(), m.ip[0], m.ip[1], m.ip[2], m.ip[3]);
                EVENTS.send(Event::MachineFound(m)).await;
            }
        };
        let (rx0, rest) = bufs.split_at_mut(256);
        let (tx0, _) = rest.split_at_mut(64);

        // (a) Known machines first (any port).
        for k in known.list.iter() {
            let _ = seen.push(k.ip);
            match Box::pin(probe(stack, k.ip, k.telnet_port, rx0, tx0, CONNECT_TIMEOUT)).await {
                Some(m) => report(m).await,
                None => EVENTS.send(Event::MachineProbe { ip: k.ip, online: false }).await,
            }
        }
        // (b) mDNS responders.
        let mut mdns: heapless::Vec<[u8; 4], 16> = heapless::Vec::new();
        Box::pin(mdns_browse(stack, &mut mdns)).await;
        info!("discovery: {} mDNS responders", mdns.len());
        for ip in mdns {
            if seen.contains(&ip) || ip == me {
                continue;
            }
            let _ = seen.push(ip);
            if let Some(m) = Box::pin(probe(stack, ip, 23, rx0, tx0, CONNECT_TIMEOUT)).await {
                report(m).await;
            }
        }
        // (c) The /24 sweep is only a fallback: skip it if anything was found.
        if found_any.get() {
            info!("discovery: done in {} ms (no sweep needed)", t0.elapsed().as_millis());
            EVENTS.send(Event::DiscoveryDone).await;
            continue;
        }
        // Sweep the /24 around our address.
        let next = Cell::new(1u16);
        let done = Cell::new(0u16);
        let mut chunks = bufs.chunks_mut(256 + 64);
        // Each worker future is boxed on its own: an array of 16 inline
        // futures (~10 KB) would sit on the 16 KB executor stack while built.
        let workers: [Pin<Box<dyn Future<Output = ()> + '_>>; PARALLEL] = core::array::from_fn(|_| {
            let (rx, tx) = chunks.next().unwrap().split_at_mut(256);
            Box::pin(sweep_worker(stack, me, &seen, &next, &done, rx, tx)) as Pin<Box<dyn Future<Output = ()> + '_>>
        });
        join_array(workers).await;
        info!("discovery: done in {} ms", t0.elapsed().as_millis());
        EVENTS.send(Event::DiscoveryDone).await;
    }
}
