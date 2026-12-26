// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The part of a server that says where actions are.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use slath_runner_lib::client::Server;

/// A server that has the actions of `x` in `a`, but not `x/none`. It also
/// notes how many it was asked for each time.
pub fn places() -> (Server, Arc<Mutex<Vec<usize>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let all = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut from = BufReader::new(&stream);
            let mut size = 0;
            for line in from.by_ref().lines().map(Result::unwrap) {
                let line = line.to_ascii_lowercase();
                if let Some(length) = line.strip_prefix("content-length: ") {
                    size = length.parse().unwrap();
                }
                if line.is_empty() {
                    break;
                }
            }
            let mut body = vec![0; size];
            from.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let actions = body["actions"].as_array().unwrap().iter();
            let actions = actions.map(|action| match action["repository"].as_str().unwrap() {
                "x/none" => json!({"problem": "It isn't there."}),
                name => json!({"repository": name.replace("x/", "a/")}),
            });
            let actions: Vec<Value> = actions.collect();
            all.lock().unwrap().push(actions.len());
            let answer = json!({ "actions": actions }).to_string();
            let head = "HTTP/1.1 200 OK\r\nslath-runner-protocol: 1\r\nconnection: close";
            let size = answer.len();
            write!(stream, "{head}\r\ncontent-length: {size}\r\n\r\n{answer}").unwrap();
        }
    });
    (Server::new(&url, None).unwrap(), asked)
}
