use std::collections::BTreeSet;
use std::net::{TcpStream, ToSocketAddrs};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::http::Uri;
use tungstenite::{Message, WebSocket};

use crate::recognizer::Recognizer;

const TIMEOUT: Duration = Duration::from_secs(20);
const REFRESH: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(30);

pub fn follow(url: &str, token: &str, rec: &Recognizer) -> ! {
    let mut known = Vec::new();
    let mut failure = String::new();
    loop {
        match names(url, token).and_then(|names| learn(names, &mut known, rec)) {
            Ok(()) => {
                if !failure.is_empty() {
                    eprintln!("Home Assistant: connected again");
                    failure.clear();
                }
                thread::sleep(REFRESH);
            }
            Err(e) => {
                if e != failure {
                    eprintln!("Home Assistant: {e}; keeping {} names", known.len());
                    failure = e;
                }
                thread::sleep(RETRY);
            }
        }
    }
}

fn learn(names: Vec<String>, known: &mut Vec<String>, rec: &Recognizer) -> Result<(), String> {
    if names != *known {
        rec.set_names(names.clone())?;
        eprintln!("Home Assistant: {} names", names.len());
        *known = names;
    }
    Ok(())
}

fn names(url: &str, token: &str) -> Result<Vec<String>, String> {
    let mut hass = Connection::open(url, token)?;
    let exposed = hass.call(json!({"type": "homeassistant/expose_entity/list"}))?;
    let ids = exposed_ids(&exposed);
    let areas = hass.call(json!({"type": "config/area_registry/list"}))?;
    let floors = hass.call(json!({"type": "config/floor_registry/list"}))?;
    let (entries, states) = if ids.is_empty() {
        (Value::Null, Value::Null)
    } else {
        (
            hass.call(json!({"type": "config/entity_registry/get_entries", "entity_ids": ids}))?,
            hass.first_event(json!({"type": "subscribe_entities", "entity_ids": ids}))?,
        )
    };
    Ok(collect(&areas, &floors, &entries, &states))
}

fn exposed_ids(exposed: &Value) -> Vec<&str> {
    let entities = exposed["exposed_entities"].as_object().into_iter().flatten();
    entities.filter(|(_, assistants)| assistants["conversation"] == true).map(|(id, _)| id.as_str()).collect()
}

fn collect(areas: &Value, floors: &Value, entries: &Value, states: &Value) -> Vec<String> {
    let places = [areas, floors].into_iter().filter_map(Value::as_array).flatten();
    let entries = entries.as_object().into_iter().flat_map(|e| e.values());
    let states = states["a"].as_object().into_iter().flat_map(|s| s.values());
    let aliases = places.clone().chain(entries).filter_map(|item| item["aliases"].as_array()).flatten();
    let names = aliases
        .chain(places.map(|place| &place["name"]))
        .chain(states.map(|state| &state["a"]["friendly_name"]))
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty());
    names.map(str::to_string).collect::<BTreeSet<_>>().into_iter().collect()
}

struct Connection {
    socket: WebSocket<TcpStream>,
    last_id: u64,
}

impl Connection {
    fn open(url: &str, token: &str) -> Result<Self, String> {
        let (address, endpoint) = endpoint(url)?;
        let stream = connect(&address)?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
        let (socket, _) = tungstenite::client(endpoint, stream).map_err(|e| e.to_string())?;
        let mut hass = Connection { socket, last_id: 0 };
        hass.read()?;
        hass.send(&json!({"type": "auth", "access_token": token}))?;
        match hass.read()?["type"].as_str() {
            Some("auth_ok") => Ok(hass),
            _ => Err("the token is refused".into()),
        }
    }

    fn call(&mut self, command: Value) -> Result<Value, String> {
        self.request(command, "result")
    }

    fn first_event(&mut self, command: Value) -> Result<Value, String> {
        self.request(command, "event")
    }

    fn request(&mut self, mut command: Value, wanted: &str) -> Result<Value, String> {
        self.last_id += 1;
        command["id"] = self.last_id.into();
        self.send(&command)?;
        loop {
            let mut answer = self.read()?;
            if answer["id"] != self.last_id {
                continue;
            }
            if answer["success"] == false {
                return Err(format!("{}: {}", command["type"], answer["error"]["message"]));
            }
            if answer["type"] == wanted {
                return Ok(answer[wanted].take());
            }
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        self.socket.send(Message::text(message.to_string())).map_err(|e| e.to_string())
    }

    fn read(&mut self) -> Result<Value, String> {
        loop {
            match self.socket.read().map_err(|e| e.to_string())? {
                Message::Text(text) => return serde_json::from_str(&text).map_err(|e| e.to_string()),
                Message::Close(_) => return Err("the connection was closed".into()),
                _ => {}
            }
        }
    }
}

fn connect(address: &str) -> Result<TcpStream, String> {
    let mut failure = "no address".to_string();
    for candidate in address.to_socket_addrs().map_err(|e| format!("{address}: {e}"))? {
        match TcpStream::connect_timeout(&candidate, TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => failure = e.to_string(),
        }
    }
    Err(format!("{address}: {failure}"))
}

fn endpoint(url: &str) -> Result<(String, Uri), String> {
    let uri: Uri = url.trim_end_matches('/').parse().map_err(|e| format!("{url}: {e}"))?;
    let host = uri.host().ok_or_else(|| format!("{url}: no host"))?;
    if uri.scheme_str() != Some("http") {
        return Err(format!("{url}: must start with http://"));
    }
    let address = format!("{host}:{}", uri.port_u16().unwrap_or(80));
    let path = uri.path().trim_end_matches('/').trim_end_matches("/api");
    let endpoint = format!("ws://{address}{path}/api/websocket").parse().map_err(|e| format!("{url}: {e}"))?;
    Ok((address, endpoint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_usual_addresses() {
        let of = |url| endpoint(url).map(|(address, endpoint)| (address, endpoint.to_string()));
        let plain = Ok(("ha.local:8123".to_string(), "ws://ha.local:8123/api/websocket".to_string()));
        assert_eq!(of("http://ha.local:8123"), plain);
        assert_eq!(of("http://ha.local:8123/"), plain);
        assert_eq!(of("http://ha.local:8123/api"), plain);
        assert_eq!(of("http://ha.local/x/").unwrap().1, "ws://ha.local:80/x/api/websocket");
        assert!(of("https://ha.local").is_err());
        assert!(of("ha.local").is_err());
    }

    #[test]
    fn keeps_only_what_the_assistant_may_use() {
        let exposed = json!({"exposed_entities": {
            "light.desk": {"conversation": true},
            "light.shed": {"conversation": false, "cloud.alexa": true},
        }});
        assert_eq!(exposed_ids(&exposed), ["light.desk"]);
        assert!(exposed_ids(&json!({})).is_empty());
    }

    #[test]
    fn collects_names_and_aliases_once() {
        let areas = json!([{"name": "Kitchen", "aliases": ["kuchnia", "Desk"]}, {"name": "Hall", "aliases": []}]);
        let floors = json!([{"name": "Attic", "aliases": [" strych "]}]);
        let entries = json!({"light.desk": {"aliases": [null, "lampka"]}, "light.new": null});
        let states = json!({"a": {"light.desk": {"s": "on", "a": {"friendly_name": "Desk"}}, "light.new": {"a": {}}}});
        let names = collect(&areas, &floors, &entries, &states);
        assert_eq!(names, ["Attic", "Desk", "Hall", "Kitchen", "kuchnia", "lampka", "strych"]);
        assert!(collect(&Value::Null, &Value::Null, &Value::Null, &Value::Null).is_empty());
    }
}
