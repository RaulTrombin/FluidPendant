//! Captive portal services on the SoftAP stack: DHCP, catch-all DNS and the
//! setup web server. They idle harmlessly while the AP is down.

use defmt::{debug, warn};
use embassy_net::{
    IpListenEndpoint, Stack,
    tcp::TcpSocket,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::Duration;
use embedded_io_async::Write;
use portal::http::{self, Parse, Route};

use crate::net::{PROV, ProvState, SCAN, SUBMIT};

#[embassy_executor::task]
pub async fn dhcp_task(stack: Stack<'static>) {
    let (mut rxm, mut txm) = ([PacketMetadata::EMPTY; 4], [PacketMetadata::EMPTY; 4]);
    let (mut rxb, mut txb) = ([0u8; 1024], [0u8; 1024]);
    let mut sock = UdpSocket::new(stack, &mut rxm, &mut rxb, &mut txm, &mut txb);
    if sock.bind(portal::dhcp::SERVER_PORT).is_err() {
        warn!("dhcp: bind failed");
        return;
    }
    let mut server = portal::dhcp::Server::new();
    let mut buf = [0u8; 600];
    let mut out = [0u8; 600];
    loop {
        let Ok((n, _from)) = sock.recv_from(&mut buf).await else { continue };
        if let Some(len) = server.handle(&buf[..n], &mut out) {
            let to = (core::net::Ipv4Addr::BROADCAST, portal::dhcp::CLIENT_PORT);
            if sock.send_to(&out[..len], to).await.is_err() {
                warn!("dhcp: send failed");
            }
        }
    }
}

#[embassy_executor::task]
pub async fn dns_task(stack: Stack<'static>) {
    let (mut rxm, mut txm) = ([PacketMetadata::EMPTY; 4], [PacketMetadata::EMPTY; 4]);
    let (mut rxb, mut txb) = ([0u8; 768], [0u8; 768]);
    let mut sock = UdpSocket::new(stack, &mut rxm, &mut rxb, &mut txm, &mut txb);
    if sock.bind(portal::dns::PORT).is_err() {
        warn!("dns: bind failed");
        return;
    }
    let mut buf = [0u8; 512];
    let mut out = [0u8; 512];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf).await else { continue };
        if let Some(len) = portal::dns::answer(&buf[..n], portal::AP_IP, &mut out) {
            let _ = sock.send_to(&out[..len], from).await;
        }
    }
}

#[embassy_executor::task]
pub async fn http_task(id: u8, stack: Stack<'static>) {
    let mut rx = [0u8; 1024];
    let mut tx = [0u8; 1536];
    let mut req = [0u8; 1536];
    let mut scan_rx = SCAN.receiver().unwrap();
    let mut prov_rx = PROV.receiver().unwrap();
    loop {
        let mut sock = TcpSocket::new(stack, &mut rx, &mut tx);
        sock.set_timeout(Some(Duration::from_secs(10)));
        if sock.accept(IpListenEndpoint { addr: None, port: 80 }).await.is_err() {
            continue;
        }
        debug!("http[{}]: connection", id);
        let mut len = 0;
        let route_end = loop {
            match sock.read(&mut req[len..]).await {
                Ok(0) | Err(_) => break None,
                Ok(n) => len += n,
            }
            match http::parse(&req[..len]) {
                Parse::Incomplete if len < req.len() => continue,
                Parse::Done { .. } => break Some(()),
                _ => break None,
            }
        };
        if route_end.is_none() {
            let _ = sock.write_all(http::REDIRECT.as_bytes()).await;
            sock.close();
            let _ = sock.flush().await;
            continue;
        }
        let Parse::Done { route, .. } = http::parse(&req[..len]) else { continue };
        let mut head: heapless::String<256> = heapless::String::new();
        let mut body: heapless::String<1200> = heapless::String::new();
        let res = match route {
            Route::Index => {
                http::header(&mut head, "200 OK", "text/html; charset=utf-8", portal::INDEX_HTML_GZ.len(), true);
                let _ = sock.write_all(head.as_bytes()).await;
                sock.write_all(portal::INDEX_HTML_GZ).await
            }
            Route::Scan => {
                let list = scan_rx.try_get().unwrap_or_default();
                let _ = body.push('[');
                for (i, n) in list.iter().enumerate() {
                    if i > 0 {
                        let _ = body.push(',');
                    }
                    let _ = body.push_str("{\"ssid\":");
                    let _ = http::json_str(&mut body, &n.ssid);
                    let _ = core::fmt::Write::write_fmt(
                        &mut body,
                        format_args!(",\"rssi\":{},\"lock\":{}}}", n.rssi, n.secure),
                    );
                }
                let _ = body.push(']');
                json(&mut sock, &mut head, "200 OK", &body).await
            }
            Route::Status => {
                let _ = match prov_rx.try_get().unwrap_or(ProvState::Idle) {
                    ProvState::Idle => body.push_str("{\"state\":\"idle\"}").map_err(|_| ()),
                    ProvState::Testing => body.push_str("{\"state\":\"testing\"}").map_err(|_| ()),
                    ProvState::Ok(ip) => core::fmt::Write::write_fmt(
                        &mut body,
                        format_args!("{{\"state\":\"ok\",\"ip\":\"{}.{}.{}.{}\"}}", ip[0], ip[1], ip[2], ip[3]),
                    )
                    .map_err(|_| ()),
                    ProvState::Fail(why) => {
                        let _ = body.push_str("{\"state\":\"fail\",\"why\":");
                        let _ = http::json_str(&mut body, why);
                        body.push('}').map_err(|_| ())
                    }
                };
                json(&mut sock, &mut head, "200 OK", &body).await
            }
            Route::Connect(form) => match portal::form::parse(form) {
                Ok(sub) => {
                    PROV.sender().send(ProvState::Testing);
                    let _ = SUBMIT.try_send(sub);
                    json(&mut sock, &mut head, "200 OK", "{\"ok\":true}").await
                }
                Err(e) => {
                    PROV.sender().send(ProvState::Fail(e.text()));
                    json(&mut sock, &mut head, "400 Bad Request", "{\"ok\":false}").await
                }
            },
            Route::Redirect => sock.write_all(http::REDIRECT.as_bytes()).await,
        };
        if res.is_err() {
            debug!("http[{}]: write failed", id);
        }
        let _ = sock.flush().await;
        sock.close();
        let _ = sock.flush().await;
    }
}

async fn json(
    sock: &mut TcpSocket<'_>,
    head: &mut heapless::String<256>,
    status: &str,
    body: &str,
) -> Result<(), embassy_net::tcp::Error> {
    http::header(head, status, "application/json", body.len(), false);
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(body.as_bytes()).await
}
