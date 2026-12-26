// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! A repository on another server, as plain files.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;

/// Serves the files of a directory, which is all that Git needs after
/// `git update-server-info`. Returns the port.
pub fn serve(top: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0_u8; 4096];
            let size = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..size]).into_owned();
            let path = request.split([' ', '?']).nth(1).unwrap_or("/");
            let file = std::fs::read(top.join(path.trim_start_matches('/')));
            let (status, body) =
                file.map_or(("404 Not Found", Vec::new()), |body| ("200 OK", body));
            let size = body.len();
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {size}\r\nConnection: close");
            let _ = stream.write_all(format!("{head}\r\n\r\n").as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    port
}
