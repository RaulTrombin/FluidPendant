//! FluidNC telnet session task: socket I/O around the sans-IO
//! [`session::Core`].
//!
//! Realtime bytes (feed hold, jog cancel, overrides) have their own channel
//! and are written to the socket as soon as they arrive, ahead of any line.
//! After a drop the socket is reopened with backoff, but nothing queued
//! before the drop is ever resent.

extern crate alloc;

use alloc::{boxed::Box, vec, vec::Vec};

use app::{Event, records::MachineAddr};
use defmt::{info, warn};
use embassy_futures::select::{Either4, select4};
use embassy_net::{Stack, tcp::TcpSocket};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Ticker, Timer, with_timeout};
use embedded_io_async::Write;
use fluidnc_proto::PathBuf;
use session::{Core, Out};

use crate::EVENTS;

#[derive(Clone)]
pub enum SessionCmd {
    Connect(MachineAddr),
    Disconnect,
    Line(heapless::String<64>),
    List { path: PathBuf, offset: u16 },
}

pub static SESSION: Channel<CriticalSectionRawMutex, SessionCmd, 8> = Channel::new();
static REALTIME: Channel<CriticalSectionRawMutex, u8, 16> = Channel::new();

/// Queue a realtime byte. Never blocks; FEED_HOLD must not wait behind lines.
pub fn send_realtime(b: u8) {
    if REALTIME.try_send(b).is_err() {
        warn!("realtime queue full, dropped 0x{:02x}", b);
    }
}

fn now() -> u64 {
    Instant::now().as_millis()
}

enum Exit {
    Disconnect,
    Switch(MachineAddr),
    Lost { busy: bool },
}

#[embassy_executor::task]
pub async fn session_task(stack: Stack<'static>) {
    // Long-lived buffers from the heap (static DRAM is reserved for the ISR stack).
    let rx_buf: &'static mut [u8] = Box::leak(vec![0u8; 2048].into_boxed_slice());
    let tx_buf: &'static mut [u8] = Box::leak(vec![0u8; 768].into_boxed_slice());
    let mut target: Option<MachineAddr> = None;
    let mut failures: u32 = 0;
    loop {
        let Some(addr) = target.clone() else {
            // Idle: wait for a Connect; other commands are meaningless here.
            if let SessionCmd::Connect(a) = SESSION.receive().await {
                target = Some(a);
                failures = 0;
            }
            while REALTIME.try_receive().is_ok() {}
            continue;
        };
        let exit = run(stack, &addr, rx_buf, tx_buf).await;
        // Drop anything queued for the old connection: never resend.
        while REALTIME.try_receive().is_ok() {}
        match exit {
            Exit::Disconnect => {
                target = None;
                continue;
            }
            Exit::Switch(a) => {
                target = Some(a);
                failures = 0;
                continue;
            }
            Exit::Lost { busy } => {
                EVENTS.send(if busy { Event::SessionBusy } else { Event::SessionLost }).await;
                failures = failures.saturating_add(1);
            }
        }
        // Backoff 1, 2, 4, 8 s; commands still work while waiting.
        let wait = Duration::from_secs(1u64 << failures.min(3));
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left == Duration::from_ticks(0) {
                break;
            }
            match with_timeout(left, SESSION.receive()).await {
                Ok(SessionCmd::Disconnect) => {
                    target = None;
                    break;
                }
                Ok(SessionCmd::Connect(a)) => {
                    target = Some(a);
                    failures = 0;
                    break;
                }
                Ok(_) => {} // lines/listings while offline are dropped
                Err(_) => break,
            }
        }
    }
}

async fn run(stack: Stack<'static>, addr: &MachineAddr, rx_buf: &mut [u8], tx_buf: &mut [u8]) -> Exit {
    let mut sock = TcpSocket::new(stack, rx_buf, tx_buf);
    sock.set_timeout(Some(Duration::from_secs(10)));
    sock.set_nagle_enabled(false);
    let ep = (core::net::Ipv4Addr::from(addr.ip), addr.telnet_port);
    info!("session: connecting {}.{}.{}.{}:{}", addr.ip[0], addr.ip[1], addr.ip[2], addr.ip[3], addr.telnet_port);
    match with_timeout(Duration::from_secs(4), sock.connect(ep)).await {
        Ok(Ok(())) => info!("session: TCP connected"),
        r => {
            warn!("session: connect failed ({})", defmt::Debug2Format(&r));
            return Exit::Lost { busy: false };
        }
    }
    let mut core = Core::new();
    // `Out` can hold an ~800 B event: keep the batch on the heap, not in the
    // task's static future.
    let mut outs: Vec<Out> = Vec::with_capacity(4);
    core.on_connect(now(), &mut |o| {
        outs.push(o);
    });
    let mut buf = [0u8; 256];
    let mut tick = Ticker::every(Duration::from_millis(50));
    loop {
        // Execute everything the core produced.
        let batch = core::mem::take(&mut outs);
        for o in batch {
            match o {
                Out::Write(w) => {
                    if sock.write_all(w.as_bytes()).await.is_err() {
                        return Exit::Lost { busy: core.refused(now()) };
                    }
                }
                Out::Event(e) => EVENTS.send(e).await,
                Out::Close => {
                    warn!("session: closing ({})", defmt::Debug2Format(&core.close_reason));
                    sock.abort();
                    let _ = sock.flush().await;
                    return Exit::Lost { busy: false };
                }
            }
        }
        let t = now();
        match select4(sock.read(&mut buf), REALTIME.receive(), SESSION.receive(), tick.next()).await {
            Either4::First(Ok(0)) | Either4::First(Err(_)) => {
                let busy = core.refused(now());
                info!("session: socket closed (busy={})", busy);
                return Exit::Lost { busy };
            }
            Either4::First(Ok(n)) => core.on_bytes(&buf[..n], t, &mut |o| {
                outs.push(o);
            }),
            Either4::Second(b) => {
                // Realtime: straight to the socket, then flush.
                if sock.write_all(&[b]).await.is_err() || sock.flush().await.is_err() {
                    return Exit::Lost { busy: false };
                }
            }
            Either4::Third(cmd) => match cmd {
                SessionCmd::Line(l) => core.send_line(&l, t, &mut |o| {
                    outs.push(o);
                }),
                SessionCmd::List { path, offset } => core.list(&path, offset, t, &mut |o| {
                    outs.push(o);
                }),
                SessionCmd::Disconnect => {
                    sock.close();
                    let _ = with_timeout(Duration::from_millis(300), sock.flush()).await;
                    return Exit::Disconnect;
                }
                SessionCmd::Connect(a) => {
                    sock.close();
                    let _ = with_timeout(Duration::from_millis(300), sock.flush()).await;
                    if a.same_endpoint(addr) {
                        // Reconnect requested to the same machine.
                        Timer::after_millis(200).await;
                    }
                    return Exit::Switch(a);
                }
            },
            Either4::Fourth(()) => core.tick(t, &mut |o| {
                outs.push(o);
            }),
        }
    }
}
