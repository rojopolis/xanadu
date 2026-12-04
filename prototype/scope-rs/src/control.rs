//! The knob service talks to the scope over a Unix socket, one command per line:
//!   holding        the knob is being held (draw the filling ring)
//!   cancel         released before the hold opened the menu
//!   menu           open the menu
//!   turn N         N detents (negative = anticlockwise) while the menu is open
//!   click          select
//!   back           up a level (closes the menu from the top)
//!   volume N       the volume just changed to N (0-100): show it
//! The scope answers "menu open" / "menu closed" so the knob knows where turns go.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cmd {
    Holding,
    Cancel,
    Menu,
    Turn(i32),
    Click,
    Back,
    Volume(u32),
}

fn parse(line: &str) -> Option<Cmd> {
    let mut w = line.split_whitespace();
    Some(match (w.next()?, w.next()) {
        ("holding", _) => Cmd::Holding,
        ("cancel", _) => Cmd::Cancel,
        ("menu", _) => Cmd::Menu,
        ("turn", Some(n)) => Cmd::Turn(n.parse().ok()?),
        ("click", _) => Cmd::Click,
        ("back", _) => Cmd::Back,
        ("volume", Some(n)) => Cmd::Volume(n.parse().ok()?),
        _ => return None,
    })
}

pub struct Control {
    listener: UnixListener,
    clients: Vec<(UnixStream, Vec<u8>)>,
}

impl Control {
    pub fn bind(path: &str) -> std::io::Result<Control> {
        let _ = std::fs::remove_file(path); // left over from a previous run
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        Ok(Control { listener, clients: Vec::new() })
    }

    /// Commands received since the last call (never blocks).
    pub fn poll(&mut self) -> Vec<Cmd> {
        while let Ok((s, _)) = self.listener.accept() {
            if s.set_nonblocking(true).is_ok() {
                self.clients.push((s, Vec::new()));
            }
        }
        let mut cmds = Vec::new();
        let mut buf = [0u8; 512];
        self.clients.retain_mut(|(s, pending)| loop {
            match s.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    while let Some(i) = pending.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=i).collect();
                        cmds.extend(parse(&String::from_utf8_lossy(&line)));
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        });
        cmds
    }

    pub fn send(&mut self, msg: &str) {
        let line = format!("{msg}\n");
        self.clients.retain_mut(|(s, _)| s.write_all(line.as_bytes()).is_ok());
    }
}
