use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn read_after_accept(reset_mode: bool) -> (io::Result<u8>, Duration) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let (ready, wait) = mpsc::channel();
    let client = thread::spawn(move || {
        let mut stream = TcpStream::connect(address).unwrap();
        wait.recv().unwrap();
        thread::sleep(Duration::from_millis(180));
        let _ = stream.write_all(&[42]);
    });
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
            Err(error) => panic!("Accept failed: {error}"),
        }
    };
    if reset_mode {
        stream.set_nonblocking(false).unwrap();
    }
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let begin = Instant::now();
    ready.send(()).unwrap();
    let mut data = [0];
    let result = stream.read_exact(&mut data).map(|()| data[0]);
    let elapsed = begin.elapsed();
    client.join().unwrap();
    (result, elapsed)
}

fn main() {
    let (old, old_time) = read_after_accept(false);
    println!("{} old accepted-socket read: {old:?} in {old_time:?}", std::env::consts::OS);
    let (new, new_time) = read_after_accept(true);
    println!("{} fixed accepted-socket read: {new:?} in {new_time:?}", std::env::consts::OS);
    assert_eq!(new.unwrap(), 42);
    assert!(new_time >= Duration::from_millis(150));
}
