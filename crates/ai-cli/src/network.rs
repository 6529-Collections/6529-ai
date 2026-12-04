//! `network`: the 6529 AI network as this computer sees it, from
//! `GET /ai/v1/network`: the transport and what peers see, whether it
//! serves, the entry other computers list it with in `providers`, the
//! providers it lists and what came of each, its peers, and the models the
//! listed providers offer.

use serde_json::Value;

use crate::{s, table};

/// The most addresses in a provider's contact.
const MAX_CONTACT: usize = 3;

/// `n` and the noun, with an s unless `n` is 1.
fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// Whether a multiaddr is on this machine's loopback, which no other
/// computer can dial.
fn loopback(addr: &str) -> bool {
    addr.starts_with("/ip4/127.") || addr.starts_with("/ip6/::1/")
}

/// One line on the transport and what peers see, and one on Tor while it
/// hasn't connected.
fn transport(t: &Value) -> String {
    let mode = t["mode"].as_str().unwrap_or("direct");
    let mut out = match mode {
        "tor" if t["allowDirect"] == Value::Bool(true) => {
            "transport tor: peers see Tor, except providers with no onion address, which see this computer's IP address\n"
                .to_string()
        }
        "tor" => "transport tor: peers see Tor, never this computer's IP address\n".to_string(),
        "both" => "transport both: peers see this computer's onion address and its IP address\n".to_string(),
        _ => "transport direct: peers see this computer's IP address\n".to_string(),
    };
    let tor = &t["tor"];
    if tor.is_object() && tor["connectedMs"].is_null() {
        out.push_str(&format!("tor is connecting: {}\n", s(&tor["progress"])));
        if let Some(b) = tor["blocked"].as_str() {
            out.push_str(&format!("tor can't connect: {b}\n"));
        }
    }
    if let Some(state) = t["onionState"].as_str() {
        out.push_str(&format!("onion service {state}\n"));
    }
    out
}

pub(crate) fn text(v: &Value) -> String {
    if v["enabled"] != Value::Bool(true) {
        // With a choice to show, the page starts the network, and its choice
        // in network.json outlasts the config's enabled.
        return if v["choice"].is_object() {
            "the network is off: turn it on in the page, under Provider, Start\n".into()
        } else {
            "the network is off: [network] enabled = true in the config turns it on\n".into()
        };
    }
    let st = &v["status"];
    let peer = s(&st["peerId"]);
    let mut out = format!("network {} (tag {}), this computer is peer {peer}\n", s(&st["network"]), s(&st["tag"]));
    out.push_str(&transport(&st["transport"]));
    let serving = &st["serving"];
    match serving["state"].as_str() {
        Some("on") => {
            let models = serving["models"].as_array().map_or(0, Vec::len);
            out.push_str(&format!("serving {} for {}\n", count(models, "model"), s(&serving["account"])));
        }
        Some("waiting") => out.push_str(&format!("not serving yet: {}\n", s(&serving["detail"]))),
        _ => out.push_str("serving nothing: [network] offer names no model\n"),
    }
    // A document gives the announced addresses when there are any, and
    // else the ones it listens on.
    let list = |key: &str| -> Vec<String> {
        st[key].as_array().map(|a| a.iter().map(s).filter(|a| !loopback(a)).collect()).unwrap_or_default()
    };
    let announced = list("announce");
    let addrs = if announced.is_empty() {
        list("listening")
    } else {
        // The onion address stays first in the document beside announced ones.
        let onion = st["transport"]["onion"].as_str().map(String::from);
        onion.into_iter().chain(announced).collect()
    };
    let listens = st["listening"].as_array().is_some_and(|a| !a.is_empty());
    if addrs.is_empty() && listens {
        out.push_str("no address other computers can dial: it listens on this machine's loopback only\n");
    } else if addrs.is_empty() {
        out.push_str("no address other computers can dial: it listens nowhere, and only sends requests\n");
    } else {
        let quoted: Vec<String> = addrs.iter().take(MAX_CONTACT).map(|a| format!("\"{a}\"")).collect();
        out.push_str("other computers use this one with this entry under [network] in their config:\n");
        out.push_str(&format!("  [[network.providers]]\n  contact = [{}]\n", quoted.join(", ")));
        if let Some(account) = serving["account"].as_str() {
            out.push_str(&format!("  account = \"{account}\"\n"));
        }
        if addrs.len() > MAX_CONTACT {
            let rest = addrs[MAX_CONTACT..].join(", ");
            out.push_str(&format!(
                "a contact takes {MAX_CONTACT} addresses; its others, for the ones they can't reach: {rest}\n"
            ));
        }
    }
    let listed: Vec<Vec<String>> = st["listed"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    let contact = p["contact"].as_array().map(|c| c.iter().map(s).collect::<Vec<_>>().join(" "));
                    let models = p["models"].as_array().map(|m| m.iter().map(s).collect::<Vec<_>>().join(", "));
                    let about = match (p["problem"].as_str(), models.unwrap_or_default()) {
                        (Some(why), _) => why.to_string(),
                        (None, m) if m.is_empty() => "-".to_string(),
                        (None, m) => m,
                    };
                    vec![contact.unwrap_or_default(), s(&p["state"]), about]
                })
                .collect()
        })
        .unwrap_or_default();
    out.push_str(&format!("\n{} listed under providers in [network]\n", count(listed.len(), "provider")));
    if !listed.is_empty() {
        out.push_str(&table(&["CONTACT", "STATE", "MODELS, OR WHY NOT"], &listed));
    }
    let rtt = |p: &Value| p["rttMs"].as_u64().map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"));
    let peers: Vec<Vec<String>> = st["peers"]
        .as_array()
        .map(|a| a.iter().map(|p| vec![s(&p["peerId"]), s(&p["address"]), s(&p["network"]), rtt(p)]).collect())
        .unwrap_or_default();
    out.push_str(&format!("\n{}\n", count(peers.len(), "peer")));
    if !peers.is_empty() {
        out.push_str(&table(&["PEER", "ADDRESS", "NETWORK", "ROUND TRIP"], &peers));
    }
    let models: Vec<Vec<String>> = st["models"]
        .as_array()
        .map(|a| a.iter().map(|m| vec![s(&m["id"]), s(&m["modality"]), s(&m["providers"])]).collect())
        .unwrap_or_default();
    out.push_str(&format!("\n{} from other providers\n", count(models.len(), "model")));
    if !models.is_empty() {
        out.push_str(&table(&["ID", "MODALITY", "PROVIDERS"], &models));
    }
    let c = &st["counts"];
    out.push_str(&format!(
        "\nserved {}, refused {}, failed {}; sent {}, moved to another provider {}, unserved {}\n",
        s(&c["served"]),
        s(&c["refused"]),
        s(&c["failed"]),
        s(&c["sent"]),
        s(&c["failovers"]),
        s(&c["sendFailed"])
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_entry_for_other_computers_leaves_loopback_out() {
        let v = json!({"enabled": true, "status": {
            "network": "lab", "tag": "0a1b2c3d", "peerId": "12D3KooWPeer",
            "listening": ["/ip4/127.0.0.1/tcp/4529", "/ip4/192.0.2.5/tcp/4529", "/ip4/192.0.2.5/udp/4529/quic-v1"],
            "announce": [],
            "peers": [{"peerId": "12D3KooWOther", "address": "/ip4/192.0.2.6/tcp/4529", "network": "this"}],
            "models": [{"id": "qwen3-4b@0a0b0c0d", "modality": "chat", "providers": 2}],
            "serving": {"state": "on", "account": "0x42", "models": ["qwen3-4b"]},
            "counts": {"served": 3, "refused": 0, "failed": 0, "sent": 1, "failovers": 0, "sendFailed": 0},
        }});
        let t = text(&v);
        assert!(
            t.contains("  [[network.providers]]\n  contact = [\"/ip4/192.0.2.5/tcp/4529\", \"/ip4/192.0.2.5/udp/4529/quic-v1\"]\n  account = \"0x42\"\n"),
            "{t}"
        );
        assert!(!t.contains("127.0.0.1"), "{t}");
        assert!(t.contains("serving 1 model for 0x42") && t.contains("qwen3-4b@0a0b0c0d"), "{t}");
        assert!(t.contains("0 providers listed under providers in [network]"), "{t}");
        let mut announced = v.clone();
        announced["status"]["announce"] = json!([
            "/ip4/203.0.113.9/tcp/4529",
            "/ip4/203.0.113.9/udp/4529/quic-v1",
            "/ip4/192.0.2.5/tcp/4529",
            "/ip4/192.0.2.5/udp/4529/quic-v1"
        ]);
        let t = text(&announced);
        assert!(
            t.contains("\"/ip4/192.0.2.5/tcp/4529\"]\n") && !t.contains("\"/ip4/192.0.2.5/udp"),
            "three at most: {t}"
        );
        assert!(t.contains("its others, for the ones they can't reach: /ip4/192.0.2.5/udp/4529/quic-v1\n"), "{t}");
        assert!(text(&json!({"enabled": false})).starts_with("the network is off"));
    }

    #[test]
    fn the_network_off_points_to_the_page_when_the_page_can_turn_it_on() {
        let page =
            json!({"enabled": false, "status": null, "choice": {"use": false, "serve": false, "fromPage": false}});
        assert_eq!(text(&page), "the network is off: turn it on in the page, under Provider, Start\n");
        let config = json!({"enabled": false, "status": null, "choice": null});
        assert_eq!(text(&config), "the network is off: [network] enabled = true in the config turns it on\n");
    }

    #[test]
    fn the_listed_providers_show_their_state() {
        let v = json!({"enabled": true, "status": {
            "network": "lab", "tag": "0a1b2c3d", "peerId": "12D3KooWPeer", "listening": [], "announce": [],
            "peers": [], "models": [], "serving": {"state": "off"}, "counts": {},
            "listed": [
                {"contact": ["/onion3/aaaa:4529"], "state": "reached", "problem": null, "models": ["qwen3-4b", "e"]},
                {"contact": ["/ip4/198.51.100.7/tcp/4529"], "state": "unreached", "problem": "dialing it failed: refused", "models": []},
            ],
        }});
        let t = text(&v);
        assert!(t.contains("2 providers listed under providers in [network]"), "{t}");
        assert!(t.contains("/onion3/aaaa:4529") && t.contains("reached") && t.contains("qwen3-4b, e"), "{t}");
        assert!(t.contains("unreached") && t.contains("dialing it failed: refused"), "{t}");
        assert!(t.contains("it listens nowhere, and only sends requests"), "{t}");
    }

    #[test]
    fn the_transport_says_what_peers_see() {
        let onion = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
        let v = json!({"enabled": true, "status": {
            "network": "lab", "tag": "0a1b2c3d", "peerId": "12D3KooWPeer",
            "listening": [onion], "announce": [], "models": [],
            "peers": [{"peerId": "12D3KooWOther", "address": null, "network": "this", "rttMs": 1210}],
            "serving": {"state": "on", "account": "0x42", "models": ["qwen3-4b"]},
            "counts": {},
            "transport": {"mode": "tor", "allowDirect": false, "onion": onion, "onionState": "running",
                "tor": {"ready": true, "percent": 100, "progress": "connected", "connectedMs": 19209}},
        }});
        let t = text(&v);
        assert!(t.contains("transport tor: peers see Tor, never this computer's IP address\n"), "{t}");
        assert!(t.contains(&format!("  contact = [\"{onion}\"]\n")), "the onion address alone: {t}");
        assert!(t.contains("onion service running\n") && !t.contains("connecting"), "{t}");
        assert!(t.contains("ROUND TRIP") && t.contains("1210 ms"), "the round trip ping measured: {t}");
        let mut both = v.clone();
        both["status"]["transport"]["mode"] = json!("both");
        both["status"]["announce"] = json!(["/ip4/203.0.113.9/tcp/4529"]);
        let t = text(&both);
        assert!(t.contains(&format!("contact = [\"{onion}\", \"/ip4/203.0.113.9/tcp/4529\"]")), "{t}");
        let mut connecting = v.clone();
        connecting["status"]["transport"]["tor"] = json!({"progress": "40%: loading a directory", "connectedMs": null});
        assert!(text(&connecting).contains("tor is connecting: 40%: loading a directory\n"));
        let mut direct = v;
        direct["status"]["transport"] = json!({"mode": "direct"});
        assert!(text(&direct).contains("transport direct: peers see this computer's IP address\n"));
    }
}
