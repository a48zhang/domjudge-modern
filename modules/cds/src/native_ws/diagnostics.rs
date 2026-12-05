//! Nonterminal native diagnostic requests. The Java protocol has no request ID,
//! so each live requester/display/kind tuple can have one outstanding capture.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use serde_json::{json, Value};

use super::{targets, uid, Permission, Sessions};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Log,
    Snapshot,
}

impl Kind {
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "log" => Some(Self::Log),
            "snapshot" => Some(Self::Snapshot),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Snapshot => "snapshot",
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Log => "data",
            Self::Snapshot => "image",
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Pending(Arc<Mutex<BTreeSet<(u32, u32, Kind)>>>);

impl Pending {
    // Pair this with removal from the active socket registry, under the same lock.
    pub(super) fn disconnect(&self, id: u32) {
        self.0
            .lock()
            .unwrap()
            .retain(|(admin, display, _)| *admin != id && *display != id);
    }
}

impl Sessions {
    pub(super) fn request_diagnostic(&self, admin_id: u32, value: &Value) {
        let Some(kind) = Kind::parse(&value["action"]) else {
            return;
        };
        let active = self.clients.lock().unwrap();
        let mut pending = self.diagnostics.0.lock().unwrap();
        let command =
            json!({"type":"command","source":format!("{admin_id:x}"),"action":kind.name()});
        for id in targets(value) {
            let Some(display) = active
                .get(&id)
                .filter(|c| c.permission == Permission::Display)
            else {
                continue;
            };
            let key = (admin_id, id, kind);
            if pending.insert(key) && display.diagnostics.send(command.clone()).is_err() {
                pending.remove(&key);
            }
        }
    }

    pub(super) fn accept_diagnostic(&self, display_id: u32, value: &Value) {
        let Some(kind) = Kind::parse(&value["type"]) else {
            return;
        };
        let Some(admin_id) = value["target"].as_str().and_then(uid) else {
            return;
        };
        let Some(payload) = value[kind.field()].as_str() else {
            return;
        };
        let active = self.clients.lock().unwrap();
        let Some(admin) = active
            .get(&admin_id)
            .filter(|c| c.permission == Permission::CatalogAdmin)
        else {
            return;
        };
        if self
            .diagnostics
            .0
            .lock()
            .unwrap()
            .remove(&(admin_id, display_id, kind))
        {
            let mut message = json!({
                "type":kind.name(),"source":format!("{display_id:x}"),"target":format!("{admin_id:x}")
            });
            message[kind.field()] = json!(payload);
            let _ = admin.diagnostics.send(message);
        }
    }
}
