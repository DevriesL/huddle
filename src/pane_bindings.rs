use super::{read_mains_map, Hub};
use crate::util::atomic_write_private;
use miniserde::json::{self, Object, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Terminal address -> role name, kept across daemon restarts so a restored
/// herdr pane gets back the role it had before.
fn bindings_path_for(mains_path: &Path) -> PathBuf {
    if mains_path.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        mains_path.with_file_name("bindings.json")
    }
}

fn read_bindings_map(path: &Path) -> BTreeMap<String, String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Object(root)) = json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (k, v) in root.iter() {
        if let Value::String(s) = v {
            if !s.is_empty() {
                out.insert(k.clone(), s.clone());
            }
        }
    }
    out
}

fn write_bindings_map(path: &Path, data: &BTreeMap<String, String>) -> Result<(), String> {
    let mut root = Object::new();
    for (k, v) in data {
        root.insert(k.clone(), Value::String(v.clone()));
    }
    let encoded = format!("{}\n", json::to_string(&Value::Object(root)));
    atomic_write_private(path, encoded.as_bytes())
}

fn binding_scope(addr: &str) -> Option<&str> {
    crate::backend::parse_herdr_addr(addr).map(|(sess, _)| sess)
}

fn default_matches(entry_default: &str, base_default: &str, default_id: &str) -> bool {
    entry_default == default_id
        || entry_default == base_default
        || entry_default
            .strip_prefix(base_default)
            .is_some_and(|rest| {
                rest.starts_with('-')
                    && rest.len() > 1
                    && rest[1..].bytes().all(|b| b.is_ascii_digit())
            })
}

impl Hub {
    /// The role this terminal address was bound to on an earlier run, if the
    /// role belongs to this project/CLI's default family and no live agent has
    /// it now. Besides the current and base defaults, numeric suffixes such as
    /// `<base>-2` are accepted because naming while `<base>` was taken stores
    /// that suffixed default.
    pub(crate) fn bound_name(
        &self,
        addr: &str,
        base_default: &str,
        default_id: &str,
        taken: &std::collections::BTreeSet<String>,
    ) -> Option<String> {
        let bindings_path = bindings_path_for(&self.mains_path);
        if bindings_path.as_os_str().is_empty() {
            return None;
        }
        let _guard = self.mains_mu.lock().unwrap();
        let bindings = read_bindings_map(&bindings_path);
        let id = bindings.get(addr)?;
        if taken.contains(id) {
            return None;
        }
        read_mains_map(&self.mains_path)
            .get(id)
            .filter(|e| e.named && default_matches(&e.default, base_default, default_id))
            .map(|_| id.clone())
    }

    /// Remembers which role a terminal address belonged to, so a restored
    /// herdr pane gets its old role back instead of a name picked by `updated`.
    pub(crate) fn remember_binding(&self, addr: &str, id: &str) {
        let bindings_path = bindings_path_for(&self.mains_path);
        if bindings_path.as_os_str().is_empty() || addr.is_empty() || id.is_empty() {
            return;
        }
        let _guard = self.mains_mu.lock().unwrap();
        let mut data = read_bindings_map(&bindings_path);
        let scope = binding_scope(addr);
        if data.get(addr).is_some_and(|cur| cur == id)
            && !data
                .iter()
                .any(|(k, v)| k != addr && v == id && binding_scope(k) == scope)
        {
            return;
        }
        data.retain(|k, v| !(k != addr && v == id && binding_scope(k) == scope));
        data.insert(addr.to_string(), id.to_string());
        if let Err(e) = write_bindings_map(&bindings_path, &data) {
            (self.log)(&format!("remember binding failed for {addr}: {e}"));
        }
    }

    pub(crate) fn clear_binding(&self, addr: &str) {
        let bindings_path = bindings_path_for(&self.mains_path);
        if bindings_path.as_os_str().is_empty() || addr.is_empty() {
            return;
        }
        let _guard = self.mains_mu.lock().unwrap();
        let mut data = read_bindings_map(&bindings_path);
        if data.remove(addr).is_some() {
            let _ = write_bindings_map(&bindings_path, &data);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::write_mains_map;
    use crate::backend::{Backend, BackendError, Event, RunOptions, KIND_HERDR};
    use crate::hub::{
        FromInfo, MainMemoryEntry, TermRecord, LABEL_ID, LABEL_KIND, LABEL_PROJECT, LABEL_TIER,
    };
    use crate::util::random_hex;
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    struct FakeBackend {
        terms: Mutex<BTreeMap<String, TermRecord>>,
    }

    impl FakeBackend {
        fn new(list: Vec<TermRecord>) -> Arc<Self> {
            Arc::new(Self {
                terms: Mutex::new(list.into_iter().map(|r| (r.address.clone(), r)).collect()),
            })
        }
    }

    impl Backend for FakeBackend {
        fn list_detailed(&self) -> Result<Vec<TermRecord>, BackendError> {
            Ok(self.terms.lock().unwrap().values().cloned().collect())
        }

        fn get(&self, addr: &str) -> Result<TermRecord, BackendError> {
            self.terms
                .lock()
                .unwrap()
                .get(addr)
                .cloned()
                .ok_or_else(|| BackendError::NotFound(addr.into()))
        }

        fn set_labels(
            &self,
            addr: &str,
            labels: &BTreeMap<String, String>,
        ) -> Result<(), BackendError> {
            let mut terms = self.terms.lock().unwrap();
            let rec = terms
                .get_mut(addr)
                .ok_or_else(|| BackendError::NotFound(addr.into()))?;
            for (key, value) in labels {
                if value.is_empty() {
                    rec.labels.remove(key);
                } else {
                    rec.labels.insert(key.clone(), value.clone());
                }
            }
            Ok(())
        }

        fn read(&self, _addr: &str, _lines: usize) -> Result<String, BackendError> {
            Ok(String::new())
        }

        fn read_ansi(&self, _addr: &str) -> Result<String, BackendError> {
            Ok(String::new())
        }

        fn send(&self, addr: &str, _text: &str, _if_status: &str) -> Result<(), BackendError> {
            if let Some(rec) = self.terms.lock().unwrap().get_mut(addr) {
                rec.turn += 1;
            }
            Ok(())
        }

        fn send_force(&self, addr: &str, text: &str) -> Result<(), BackendError> {
            self.send(addr, text, "")
        }

        fn keys(&self, _addr: &str, _keys: &[&str]) -> Result<(), BackendError> {
            Ok(())
        }

        fn interrupt(&self, _addr: &str) -> Result<(), BackendError> {
            Ok(())
        }

        fn kill(&self, addr: &str) -> Result<(), BackendError> {
            self.terms.lock().unwrap().remove(addr);
            Ok(())
        }

        fn remove(&self, _addr: &str) -> Result<(), BackendError> {
            Ok(())
        }

        fn run(&self, _opts: &RunOptions) -> Result<TermRecord, BackendError> {
            Err(BackendError::Other("unused".into()))
        }

        fn watch_events(
            &self,
            stop: Arc<AtomicBool>,
            _on_event: Arc<dyn Fn(Event) + Send + Sync>,
        ) -> Result<(), BackendError> {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(())
        }
    }

    fn new_hub(dir: &Path, backend: Arc<FakeBackend>) -> Arc<Hub> {
        Hub::new(
            backend,
            dir.join("mains.json"),
            dir.join("deliveries.json"),
            dir.join("questions"),
            dir.join("turns"),
            dir.join("results"),
            dir.join("ops"),
            Arc::new(AtomicBool::new(true)),
            Arc::new(|_| {}),
        )
    }

    fn record(project: &Path, addr: &str, raw: &str) -> TermRecord {
        TermRecord {
            backend: KIND_HERDR.into(),
            session: "s".into(),
            address: addr.into(),
            raw_address: raw.into(),
            state: "live".into(),
            reported: true,
            has_status: true,
            status_app: "claude".into(),
            status_state: "idle".into(),
            cwd: project.display().to_string(),
            ..Default::default()
        }
    }

    fn env_from(pairs: &[(&str, &str)]) -> FromInfo {
        let mut map = BTreeMap::new();
        for &(key, value) in pairs {
            map.insert(key.to_string(), value.to_string());
        }
        FromInfo {
            pid: 1234,
            cwd: None,
            env: if map.is_empty() { None } else { Some(map) },
        }
    }

    fn write_roles(mains: &Path, roles: &BTreeMap<String, MainMemoryEntry>) {
        write_mains_map(mains, roles).unwrap();
    }

    #[test]
    fn pane_binding_restores_role_across_daemon_restart() {
        let dir = std::env::temp_dir().join(format!("huddle-hub-binding-test-{}", random_hex(4)));
        fs::create_dir_all(dir.join("alpha")).unwrap();
        let mains = dir.join("mains.json");
        let mut roles = BTreeMap::new();
        for (id, updated) in [
            ("alpha-claude", 1.0),
            ("alpha-tester", 2.0),
            ("alpha-cto", 3.0),
        ] {
            roles.insert(
                id.to_string(),
                MainMemoryEntry {
                    charter: format!("{id} charter"),
                    updated,
                    named: true,
                    default: "alpha-claude".into(),
                },
            );
        }
        write_roles(&mains, &roles);

        let mk = |addr: &str, raw: &str| record(&dir.join("alpha"), addr, raw);
        let new_backend = |recs| FakeBackend::new(recs);

        let hub1 = new_hub(
            &dir,
            new_backend(vec![
                mk("herdr:s:w1:p1", "w1:p1"),
                mk("herdr:s:w1:p2", "w1:p2"),
            ]),
        );
        hub1.sync_and_adopt().unwrap();
        assert_eq!(hub1.agent_at("herdr:s:w1:p1").unwrap().id, "alpha-cto");
        assert_eq!(hub1.agent_at("herdr:s:w1:p2").unwrap().id, "alpha-tester");
        assert!(dir.join("bindings.json").is_file());

        let mut roles = read_mains_map(&mains);
        roles.get_mut("alpha-tester").unwrap().updated = 10.0;
        write_roles(&mains, &roles);

        let hub2 = new_hub(
            &dir,
            new_backend(vec![
                mk("herdr:s:w1:p1", "w1:p1"),
                mk("herdr:s:w1:p2", "w1:p2"),
            ]),
        );
        hub2.sync_and_adopt().unwrap();
        assert_eq!(hub2.agent_at("herdr:s:w1:p1").unwrap().id, "alpha-cto");
        assert_eq!(hub2.agent_at("herdr:s:w1:p2").unwrap().id, "alpha-tester");

        let a1 = hub2.agent_at("herdr:s:w1:p1").unwrap();
        hub2.rename_main(&a1, "alpha-lead").unwrap();
        let hub3 = new_hub(
            &dir,
            new_backend(vec![
                mk("herdr:s:w1:p1", "w1:p1"),
                mk("herdr:s:w1:p2", "w1:p2"),
            ]),
        );
        hub3.sync_and_adopt().unwrap();
        assert_eq!(hub3.agent_at("herdr:s:w1:p1").unwrap().id, "alpha-lead");
        assert_eq!(hub3.agent_at("herdr:s:w1:p2").unwrap().id, "alpha-tester");
    }

    #[test]
    fn removed_and_finished_events_preserve_bindings_for_restore() {
        let dir = std::env::temp_dir().join(format!("huddle-hub-events-test-{}", random_hex(4)));
        let project = dir.join("alpha");
        fs::create_dir_all(&project).unwrap();
        let mains = dir.join("mains.json");
        let mut roles = BTreeMap::new();
        for (id, updated) in [("alpha-cto", 3.0), ("alpha-tester", 2.0)] {
            roles.insert(
                id.to_string(),
                MainMemoryEntry {
                    charter: format!("{id} charter"),
                    updated,
                    named: true,
                    default: "alpha-claude".into(),
                },
            );
        }
        write_roles(&mains, &roles);

        let p1 = "herdr:s:w1:p1";
        let p2 = "herdr:s:w1:p2";
        let new_backend = || {
            FakeBackend::new(vec![
                record(&project, p1, "w1:p1"),
                record(&project, p2, "w1:p2"),
            ])
        };

        let hub1 = new_hub(&dir, new_backend());
        hub1.sync_and_adopt().unwrap();
        assert_eq!(hub1.agent_at(p1).unwrap().id, "alpha-cto");
        assert_eq!(hub1.agent_at(p2).unwrap().id, "alpha-tester");

        hub1.handle_event(Event::Removed {
            terminal: p1.into(),
        });
        hub1.handle_event(Event::Finished {
            terminal: p2.into(),
        });
        assert!(!hub1.terms.read().unwrap().contains_key(p1));
        assert!(!hub1.terms.read().unwrap().contains_key(p2));
        let bindings = read_bindings_map(&bindings_path_for(&mains));
        assert_eq!(bindings.get(p1).map(String::as_str), Some("alpha-cto"));
        assert_eq!(bindings.get(p2).map(String::as_str), Some("alpha-tester"));

        let mut roles = read_mains_map(&mains);
        roles.get_mut("alpha-cto").unwrap().updated = 2.0;
        roles.get_mut("alpha-tester").unwrap().updated = 3.0;
        write_roles(&mains, &roles);
        let backend2 = new_backend();
        let hub2 = new_hub(&dir, backend2.clone());
        hub2.sync_and_adopt().unwrap();
        assert_eq!(hub2.agent_at(p1).unwrap().id, "alpha-cto");
        assert_eq!(hub2.agent_at(p2).unwrap().id, "alpha-tester");

        backend2
            .terms
            .lock()
            .unwrap()
            .get_mut(p1)
            .unwrap()
            .status_app = "bash".into();
        hub2.sync_and_adopt().unwrap();
        let bindings = read_bindings_map(&bindings_path_for(&mains));
        assert!(!bindings.contains_key(p1));
        assert_eq!(bindings.get(p2).map(String::as_str), Some("alpha-tester"));

        hub2.close(&env_from(&[]), "alpha-tester").unwrap();
        assert!(read_bindings_map(&bindings_path_for(&mains)).is_empty());
    }

    #[test]
    fn remember_binding_deduplicates_within_same_session_only() {
        let dir = std::env::temp_dir().join(format!("huddle-hub-dedup-test-{}", random_hex(4)));
        fs::create_dir_all(&dir).unwrap();
        let hub = new_hub(&dir, FakeBackend::new(vec![]));
        let path = bindings_path_for(&dir.join("mains.json"));

        hub.remember_binding("herdr:s1:w1:p1", "leader");
        hub.remember_binding("herdr:s2:w1:p1", "leader");
        hub.remember_binding("herdr:s1:w1:p2", "leader");
        let bindings = read_bindings_map(&path);
        assert!(!bindings.contains_key("herdr:s1:w1:p1"));
        assert_eq!(bindings["herdr:s1:w1:p2"], "leader");
        assert_eq!(bindings["herdr:s2:w1:p1"], "leader");

        hub.remember_binding("t1", "leader");
        hub.remember_binding("t2", "leader");
        let bindings = read_bindings_map(&path);
        assert!(!bindings.contains_key("t1"));
        assert_eq!(bindings["t2"], "leader");
        assert_eq!(bindings["herdr:s1:w1:p2"], "leader");
        assert_eq!(bindings["herdr:s2:w1:p1"], "leader");
    }

    #[test]
    fn bound_name_matches_base_default_when_unnamed_peer_takes_default_id() {
        let dir = std::env::temp_dir().join(format!("huddle-hub-base-default-{}", random_hex(4)));
        let project = dir.join("alpha");
        fs::create_dir_all(&project).unwrap();
        let mains = dir.join("mains.json");
        let mut roles = BTreeMap::new();
        roles.insert(
            "alpha-cto".into(),
            MainMemoryEntry {
                charter: String::new(),
                updated: 1.0,
                named: true,
                default: "alpha-claude".into(),
            },
        );
        write_roles(&mains, &roles);

        let occupant_addr = "herdr:s:w1:p1";
        let restored_addr = "herdr:s:w1:p2";
        let mut occupant = record(&project, occupant_addr, "w1:p1");
        occupant
            .labels
            .insert(LABEL_ID.into(), "alpha-claude".into());
        occupant.labels.insert(LABEL_TIER.into(), "main".into());
        occupant.labels.insert(LABEL_KIND.into(), "claude".into());
        occupant
            .labels
            .insert(LABEL_PROJECT.into(), project.display().to_string());
        let restored = record(&project, restored_addr, "w1:p2");

        let hub = new_hub(&dir, FakeBackend::new(vec![occupant, restored]));
        hub.remember_binding(restored_addr, "alpha-cto");
        hub.sync_and_adopt().unwrap();
        assert_eq!(hub.agent_at(occupant_addr).unwrap().id, "alpha-claude");
        assert_eq!(hub.agent_at(restored_addr).unwrap().id, "alpha-cto");

        let no_taken = BTreeSet::new();
        let mut roles = read_mains_map(&mains);
        roles.get_mut("alpha-cto").unwrap().default = "alpha-claude-2".into();
        write_roles(&mains, &roles);
        assert_eq!(
            hub.bound_name(restored_addr, "alpha-claude", "alpha-claude", &no_taken),
            Some("alpha-cto".into())
        );
        roles.get_mut("alpha-cto").unwrap().default = "alpha-claude-other".into();
        write_roles(&mains, &roles);
        assert_eq!(
            hub.bound_name(restored_addr, "alpha-claude", "alpha-claude", &no_taken),
            None
        );
    }

    #[test]
    fn start_main_binding_persists_deduplicates_and_restores() {
        let dir = std::env::temp_dir().join(format!("huddle-start-binding-{}", random_hex(4)));
        let project = dir.join("alpha");
        fs::create_dir_all(&project).unwrap();
        let mains_path = dir.join("mains.json");
        let mut roles = BTreeMap::new();
        for (id, updated) in [("alpha-dev", 1.0), ("alpha-newer", 9_999_999_999.0)] {
            roles.insert(
                id.into(),
                MainMemoryEntry {
                    charter: format!("{id} charter"),
                    updated,
                    named: true,
                    default: "alpha-claude".into(),
                },
            );
        }
        write_roles(&mains_path, &roles);

        let first = "herdr:s1:w1:p1";
        let second = "herdr:s1:w1:p2";
        let hub = new_hub(&dir, FakeBackend::new(vec![]));

        // Same sequence as start_main for a requested `-n` name.
        let charter = hub.remembered_charter("alpha-dev");
        hub.remember_name("alpha-dev", "alpha-dev", "alpha-claude", &charter)
            .unwrap();
        hub.remember_binding(first, "alpha-dev");
        assert!(hub.has_chosen_name("alpha-dev"));
        assert_eq!(hub.remembered_charter("alpha-dev"), "alpha-dev charter");
        let bindings = read_bindings_map(&bindings_path_for(&mains_path));
        assert_eq!(bindings.get(first).map(String::as_str), Some("alpha-dev"));

        // A later start of the same role in this session moves its binding.
        let charter = hub.remembered_charter("alpha-dev");
        hub.remember_name("alpha-dev", "alpha-dev", "alpha-claude", &charter)
            .unwrap();
        hub.remember_binding(second, "alpha-dev");
        let bindings = read_bindings_map(&bindings_path_for(&mains_path));
        assert!(!bindings.contains_key(first));
        assert_eq!(bindings.get(second).map(String::as_str), Some("alpha-dev"));

        // alpha-newer wins remembered_name; the p2 binding must win instead.
        let restore_backend = FakeBackend::new(vec![record(&project, second, "w1:p2")]);
        let restore_hub = new_hub(&dir, restore_backend);
        restore_hub.sync_and_adopt().unwrap();
        let restored = restore_hub.agent_at(second).unwrap();
        assert_eq!(restored.id, "alpha-dev");
        assert_eq!(restored.project, project.to_string_lossy());

        // Starting without `-n` only writes the binding, not mains memory.
        let unnamed = "herdr:s1:w1:p4";
        let before = fs::read_to_string(&mains_path).unwrap();
        restore_hub.remember_binding(unnamed, "alpha-claude");
        assert_eq!(fs::read_to_string(&mains_path).unwrap(), before);
        let bindings = read_bindings_map(&bindings_path_for(&mains_path));
        assert_eq!(
            bindings.get(unnamed).map(String::as_str),
            Some("alpha-claude")
        );
        assert_eq!(bindings.get(second).map(String::as_str), Some("alpha-dev"));
    }
}
