// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Ports of services that speak UDP. There are no connections, so each
//! sender gets a socket of its own towards the service. What comes back
//! there is for that sender.

use std::io;
use std::iter::once;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::thread;
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, poll};

/// How many senders are remembered. A new one takes the place of whoever
/// has been silent for the longest time: a program that asks for many names
/// uses a new port each time.
const MOST_SENDERS: usize = 256;

/// The largest datagram there is.
const LARGEST: usize = 64 * 1024;

struct Sender {
    from: SocketAddr,
    /// Connected to the service.
    socket: UdpSocket,
    heard: Instant,
}

/// Passes datagrams to a port at `localhost` on to a service, and the
/// answers back. Returns the port.
pub(crate) fn forward(port: u16, to: SocketAddr) -> io::Result<u16> {
    let local = UdpSocket::bind((Ipv4Addr::LOCALHOST, port))?;
    let port = local.local_addr()?.port();
    // Some programs try only this address for `localhost`. Not every
    // container has it.
    let other = UdpSocket::bind((Ipv6Addr::LOCALHOST, port)).ok();
    for local in [Some(local), other].into_iter().flatten() {
        // Between the news and the reading, a datagram can disappear.
        local.set_nonblocking(true)?;
        thread::Builder::new().spawn(move || {
            let mut senders = Vec::new();
            while pass_on(&local, to, &mut senders).is_ok() {}
        })?;
    }
    Ok(port)
}

/// Waits for news and passes them on. It only fails if waiting does: a
/// datagram that can't be passed on is lost, as on any network.
fn pass_on(local: &UdpSocket, to: SocketAddr, senders: &mut Vec<Sender>) -> io::Result<()> {
    let sockets = once(local).chain(senders.iter().map(|sender| &sender.socket));
    let mut news: Vec<PollFd<'_>> = sockets.map(|s| PollFd::new(s, PollFlags::IN)).collect();
    rustix::io::retry_on_intr(|| poll(&mut news, None))?;
    let mut has_news = news.iter().map(|one| !one.revents().is_empty());
    let has_news_here = has_news.next().unwrap_or_default();
    let has_news: Vec<bool> = has_news.collect();

    let mut datagram = [0; LARGEST];
    for (sender, has_news) in senders.iter_mut().zip(has_news) {
        // An error means that nobody listens there.
        if has_news && let Ok(size) = sender.socket.recv(&mut datagram) {
            sender.heard = Instant::now();
            let _ = local.send_to(&datagram[..size], sender.from);
        }
    }
    if has_news_here
        && let Ok((size, from)) = local.recv_from(&mut datagram)
        && let Ok(sender) = sender(senders, from, to)
    {
        let _ = sender.socket.send(&datagram[..size]);
    }
    Ok(())
}

fn sender(senders: &mut Vec<Sender>, from: SocketAddr, to: SocketAddr) -> io::Result<&mut Sender> {
    let at = match senders.iter().position(|known| known.from == from) {
        Some(at) => at,
        None => {
            if senders.len() >= MOST_SENDERS {
                let silent = senders.iter().enumerate();
                let silent = silent.min_by_key(|(_, sender)| sender.heard);
                let silent = silent.map(|(at, _)| at).unwrap_or_default();
                senders.swap_remove(silent);
            }
            let any: IpAddr = match to {
                SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
                SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
            };
            let socket = UdpSocket::bind((any, 0))?;
            socket.set_nonblocking(true)?;
            socket.connect(to)?;
            let heard = Instant::now();
            senders.push(Sender {
                from,
                socket,
                heard,
            });
            senders.len() - 1
        }
    };
    senders[at].heard = Instant::now();
    Ok(&mut senders[at])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn client(port: u16) -> UdpSocket {
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client.connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let soon = Duration::from_secs(5);
        client.set_read_timeout(Some(soon)).unwrap();
        client
    }

    fn ask(client: &UdpSocket, what: &[u8]) -> Vec<u8> {
        client.send(what).unwrap();
        let mut answer = vec![0; LARGEST];
        let size = client.recv(&mut answer).unwrap();
        answer.truncate(size);
        answer
    }

    #[test]
    fn conf_ci_10_answers_of_a_service_find_their_sender() {
        let service = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let to = service.local_addr().unwrap();
        thread::spawn(move || {
            let mut datagram = [0; LARGEST];
            while let Ok((size, from)) = service.recv_from(&mut datagram) {
                datagram[..size].reverse();
                let _ = service.send_to(&datagram[..size], from);
            }
        });
        let port = forward(0, to).unwrap();
        let (one, two) = (client(port), client(port));
        // The first one's answer waits while the second one asks.
        one.send(b"eno").unwrap();
        assert_eq!(ask(&two, b"owt"), b"two");
        let mut answer = [0; 8];
        let size = one.recv(&mut answer).unwrap();
        assert_eq!(&answer[..size], b"one");
        // As large as macOS sends them.
        let large = vec![7; 9_000];
        assert_eq!(ask(&one, &large), large);
        // More than are remembered: the newest are always heard.
        for n in 0..MOST_SENDERS + 50 {
            let text = n.to_string();
            let mut answer = ask(&client(port), text.as_bytes());
            answer.reverse();
            assert_eq!(answer, text.as_bytes());
        }
        assert_eq!(ask(&one, b"niaga"), b"again");
    }
}
