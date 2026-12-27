//! Stand-ins between a test and the real Redis, for outages on demand.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Forwards to `target` ("host:port") until aborted; aborting closes the listener and every connection.
pub fn proxy(listener: TcpListener, target: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        while let Ok((mut from, _)) = listener.accept().await {
            let target = target.clone();
            connections.spawn(async move {
                let mut to = TcpStream::connect(target).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
            });
        }
    })
}

/// A Redis that answers every command like one that is still loading its data.
pub fn loading(listener: TcpListener) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            connections.spawn(async move {
                let mut buffer = [0; 4096];
                while let Ok(n @ 1..) = socket.read(&mut buffer).await {
                    // Each command is one RESP array, and nothing sent here contains another `*`.
                    let commands = buffer[..n].iter().filter(|b| **b == b'*').count();
                    let reply = "-LOADING Redis is loading the dataset in memory\r\n".repeat(commands);
                    socket.write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    })
}
