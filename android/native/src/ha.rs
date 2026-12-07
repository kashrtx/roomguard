//! Direct Android connection to the Home Assistant WebSocket API.
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, client::IntoClientRequest, stream::MaybeTlsStream};

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;
type Entities = BTreeMap<String, Value>;

struct View {
    revision: u64,
    online: bool,
    message: String,
    entities: Entities,
}

pub struct Link {
    view: Arc<Mutex<View>>,
    stop: Arc<AtomicBool>,
    commands: mpsc::SyncSender<Command>,
}

struct Command {
    entity: String,
    service: String,
    code: String,
    created: Instant,
}

impl Link {
    pub fn start(url: String, token: String) -> Self {
        let view = Arc::new(Mutex::new(View {
            revision: 1, online: false, message: "Connecting to Home Assistant…".into(), entities: Entities::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, rx) = mpsc::sync_channel(2);
        let (status, stopped) = (Arc::clone(&view), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut delay = 1;
            while !stopped.load(Ordering::Relaxed) {
                while rx.try_recv().is_ok() {}
                let error = session(&url, &token, &status, &stopped, &rx).err();
                if stopped.load(Ordering::Relaxed) { break; }
                let mut view = status.lock().unwrap();
                if view.online { delay = 1; }
                view.online = false;
                view.message = error.unwrap_or("Home Assistant disconnected.").into();
                view.revision += 1;
                drop(view);
                if matches!(error, Some("Home Assistant rejected this access token." | "Enter a valid Home Assistant server address." | "Use HTTPS for a server outside your local network.")) { break; }
                for _ in 0..delay * 10 {
                    if stopped.load(Ordering::Relaxed) { return; }
                    std::thread::sleep(Duration::from_millis(100));
                }
                delay = (delay * 2).min(30);
            }
        });
        Self { view, stop, commands }
    }

    pub fn snapshot(&self, revision: u64, inventory: bool, selected: &str, sensors: &str) -> Option<Value> {
        let view = self.view.lock().ok()?;
        if !inventory && view.revision == revision { return None; }
        let panel = view.entities.get(selected);
        let mut value = json!({
            "revision": view.revision, "online": view.online, "message": view.message,
            "panel": panel,
            "sensors": sensors.split(',').take(48).filter_map(|id| view.entities.get(id)).collect::<Vec<_>>()
        });
        if inventory {
            value["entities"] = json!(view.entities.values().collect::<Vec<_>>());
        }
        Some(value)
    }

    pub fn command(&self, entity: String, service: String, code: String) -> bool {
        if !matches!(service.as_str(), "alarm_disarm" | "alarm_arm_home" | "alarm_arm_away" | "alarm_arm_night")
            || !entity.starts_with("alarm_control_panel.") || self.stop.load(Ordering::Relaxed)
        { return false; }
        if !self.view.lock().is_ok_and(|view| view.online && view.entities.contains_key(&entity)) {
            return false;
        }
        self.commands.try_send(Command { entity, service, code, created: Instant::now() }).is_ok()
    }
}

impl Drop for Link {
    fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); }
}

fn local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.segments()[0] & 0xfe00 == 0xfc00 || ip.segments()[0] & 0xffc0 == 0xfe80,
    }
}

fn connect(url: &str) -> Result<Socket, &'static str> {
    let (scheme, rest) = url.trim().trim_end_matches('/').split_once("://").ok_or("Enter a valid Home Assistant server address.")?;
    if !matches!(scheme, "http" | "https") || rest.contains(['?', '#', '@']) {
        return Err("Enter a valid Home Assistant server address.");
    }
    let secure = scheme == "https";
    let protocol = if secure { "wss" } else { "ws" };
    let request = format!("{protocol}://{rest}/api/websocket").into_client_request()
        .map_err(|_| "Enter a valid Home Assistant server address.")?;
    let uri = request.uri();
    let host = uri.host().ok_or("Enter a valid Home Assistant server address.")?.trim_matches(['[', ']']);
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let addresses = (host, port).to_socket_addrs().map_err(|_| "Could not find the Home Assistant host.")?;
    let mut eligible = addresses.filter(|address| secure || local(address.ip())).take(4).peekable();
    if eligible.peek().is_none() && !secure {
        return Err("Use HTTPS for a server outside your local network.");
    }
    let tcp = eligible.find_map(|address| TcpStream::connect_timeout(&address, Duration::from_secs(3)).ok())
        .ok_or("Could not reach Home Assistant. Check the address and network.")?;
    tcp.set_read_timeout(Some(Duration::from_secs(4))).map_err(|_| "Home Assistant connection closed.")?;
    tcp.set_write_timeout(Some(Duration::from_secs(4))).map_err(|_| "Home Assistant connection closed.")?;
    let limits = tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(12 * 1024 * 1024), max_frame_size: Some(12 * 1024 * 1024), ..Default::default()
    };
    let (mut socket, _) = tungstenite::client_tls_with_config(request, tcp, Some(limits), None)
        .map_err(|_| "Home Assistant rejected the WebSocket. Check the URL and HTTPS certificate.")?;
    let tcp = match socket.get_mut() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::Rustls(tls) => &mut tls.sock,
        _ => return Err("Unsupported Home Assistant connection."),
    };
    tcp.set_read_timeout(Some(Duration::from_millis(250))).map_err(|_| "Home Assistant connection closed.")?;
    Ok(socket)
}

fn send(socket: &mut Socket, value: Value) -> Result<(), &'static str> {
    socket.send(Message::Text(value.to_string())).map_err(|_| "Home Assistant connection closed.")
}

fn read(socket: &mut Socket) -> Result<Option<Value>, &'static str> {
    match socket.read() {
        Ok(Message::Text(text)) => serde_json::from_str(&text).map(Some).map_err(|_| "Home Assistant sent an invalid reply."),
        Ok(Message::Close(_)) => Err("Home Assistant connection closed."),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(None),
        Err(_) => Err("Home Assistant connection closed."),
    }
}

fn wait(socket: &mut Socket, stop: &AtomicBool, mut select: impl FnMut(&Value) -> bool) -> Result<Value, &'static str> {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        if let Some(value) = read(socket)? {
            if select(&value) { return Ok(value); }
        }
    }
    Err("Home Assistant did not answer in time.")
}

fn update(entities: &mut Entities, id: &str, value: &Value) -> bool {
    if !id.starts_with("alarm_control_panel.") && !id.starts_with("binary_sensor.") { return false; }
    if value.is_null() { return entities.remove(id).is_some(); }
    let attrs = &value["attributes"];
    let reduced = json!({ "id": id, "state": value["state"],
        "label": attrs["friendly_name"].as_str().unwrap_or(id),
        "class": attrs["device_class"], "next_state": attrs["next_state"],
        "delay": attrs["delay"], "elapsed": attrs["elapsed"],
        "changed": value["last_updated"] });
    if entities.get(id).is_some_and(|previous| previous == &reduced
        || previous["changed"].as_str().zip(reduced["changed"].as_str()).is_some_and(|(a, b)| a > b)) {
        return false;
    }
    entities.insert(id.to_owned(), reduced);
    true
}

fn event(entities: &mut Entities, message: &Value) -> bool {
    let data = &message["event"]["data"];
    message["type"] == "event" && data["entity_id"].as_str()
        .is_some_and(|id| update(entities, id, &data["new_state"]))
}

fn session(url: &str, token: &str, view: &Mutex<View>, stop: &AtomicBool, commands: &mpsc::Receiver<Command>) -> Result<(), &'static str> {
    let mut socket = connect(url)?;
    wait(&mut socket, stop, |v| v["type"] == "auth_required")?;
    send(&mut socket, json!({"type":"auth", "access_token":token}))?;
    if wait(&mut socket, stop, |v| matches!(v["type"].as_str(), Some("auth_ok" | "auth_invalid")))?["type"] != "auth_ok" {
        return Err("Home Assistant rejected this access token.");
    }
    send(&mut socket, json!({"id":1, "type":"subscribe_events", "event_type":"state_changed"}))?;
    if wait(&mut socket, stop, |v| v["type"] == "result" && v["id"] == 1)?["success"] != true {
        return Err("Home Assistant denied access to live updates.");
    }
    send(&mut socket, json!({"id":2, "type":"get_states"}))?;
    let mut entities = Entities::new();
    let mut early = BTreeMap::new();
    let initial = wait(&mut socket, stop, |v| {
        if v["type"] == "result" && v["id"] == 2 { return true; }
        let data = &v["event"]["data"];
        if v["type"] == "event" {
            if let Some(id) = data["entity_id"].as_str() {
                early.insert(id.to_owned(), data["new_state"].clone());
            }
        }
        false
    })?;
    let states = initial["result"].as_array().ok_or("Home Assistant denied access to entity states.")?;
    for state in states {
        if let Some(id) = state["entity_id"].as_str() { update(&mut entities, id, state); }
    }
    for (id, value) in early { update(&mut entities, &id, &value); }
    {
        let mut view = view.lock().unwrap();
        view.entities = entities;
        view.online = true;
        view.revision += 1;
        view.message = "Home Assistant connected.".into();
    }
    let mut id = 3u64;
    let mut ping = Instant::now();
    let mut last = ping;
    let mut pending: Option<(u64, Instant)> = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some((_, sent)) = pending {
            if sent.elapsed() > Duration::from_secs(8) { return Err("Home Assistant did not confirm the command."); }
        } else if let Ok(command) = commands.try_recv() {
            if command.created.elapsed() < Duration::from_secs(2) {
                let mut request = json!({"id":id, "type":"call_service", "domain":"alarm_control_panel",
                    "service":command.service, "target":{"entity_id":command.entity}});
                if !command.code.is_empty() { request["service_data"] = json!({"code":command.code}); }
                send(&mut socket, request)?;
                pending = Some((id, Instant::now()));
                id += 1;
            }
        }
        if ping.elapsed() > Duration::from_secs(20) {
            send(&mut socket, json!({"id":id, "type":"ping"}))?;
            id += 1;
            ping = Instant::now();
        }
        if last.elapsed() > Duration::from_secs(40) { return Err("Home Assistant stopped responding."); }
        if let Some(value) = read(&mut socket)? {
            last = Instant::now();
            let mut view = view.lock().unwrap();
            let mut changed = event(&mut view.entities, &value);
            if value["type"] == "result" && pending.is_some_and(|(id, _)| value["id"] == id) {
                pending = None;
                view.message = if value["success"] == true { "Home Assistant connected." } else { "Home Assistant declined the command. Check the alarm PIN or supported mode." }.into();
                changed = true;
            }
            if changed { view.revision += 1; }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn joins_a_home_assistant_server_and_streams_alarm_and_sensor_updates() {
        const ALARM: &str = "alarm_control_panel.room";
        const SENSOR: &str = "binary_sensor.door";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut ws = tungstenite::accept(tcp).unwrap();
            let push = |ws: &mut WebSocket<TcpStream>, value: Value| ws.send(Message::Text(value.to_string())).unwrap();
            let next = |ws: &mut WebSocket<TcpStream>| serde_json::from_str::<Value>(ws.read().unwrap().to_text().unwrap()).unwrap();
            push(&mut ws, json!({"type":"auth_required"}));
            assert_eq!(next(&mut ws)["access_token"], "test-token");
            push(&mut ws, json!({"type":"auth_ok"}));
            assert_eq!(next(&mut ws)["event_type"], "state_changed");
            push(&mut ws, json!({"type":"result","id":1,"success":true}));
            assert_eq!(next(&mut ws)["type"], "get_states");
            push(&mut ws, json!({"type":"event", "event":{"data":{"entity_id":SENSOR, "new_state":{"state":"on","last_updated":"2"}}}}));
            push(&mut ws, json!({"type":"result","id":2,"success":true,"result":[
                {"entity_id":ALARM,"state":"disarmed"},
                {"entity_id":SENSOR,"state":"off","last_updated":"1"}
            ]}));
            let command = next(&mut ws);
            assert_eq!(command["target"]["entity_id"], ALARM);
            assert_eq!(command["service"], "alarm_arm_away");
            assert_eq!(command["service_data"]["code"], "6543");
            push(&mut ws, json!({"type":"result","id":command["id"],"success":true}));
            push(&mut ws, json!({"type":"event", "event":{"data":{"entity_id":ALARM, "new_state":{"state":"armed_away"}}}}));
            std::thread::sleep(Duration::from_millis(500));
        });
        let link = Link::start(format!("http://{address}"), "test-token".into());
        let until = Instant::now() + Duration::from_secs(4);
        let snapshot = |wanted: &str| {
            while Instant::now() < until {
                let state = link.snapshot(0, false, ALARM, SENSOR).unwrap();
                if state["online"] == true && state["panel"]["state"] == wanted { return state; }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("missing Home Assistant state {wanted}");
        };
        assert_eq!(snapshot("disarmed")["sensors"][0]["state"], "on");
        assert!(!link.command(SENSOR.into(), "alarm_disarm".into(), String::new()));
        assert!(link.command(ALARM.into(), "alarm_arm_away".into(), "6543".into()));
        snapshot("armed_away");
        server.join().unwrap();
    }
}
