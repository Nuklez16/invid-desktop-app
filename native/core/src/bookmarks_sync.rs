//! Saved servers shared between one account's devices. Only a server's id,
//! name and address cross the API. Certificate trust, passwords and
//! "connect on startup" stay on this computer, so a server arriving from
//! another device is asked about on its first connect like any new one.
//!
//! Three lists are compared: what is saved here, what was last synced (base)
//! and what the website holds now. That tells a removal made here from a
//! server added elsewhere. Anything changed on both sides is a conflict for
//! the person to settle and is never overwritten.
use crate::{
    Servers,
    account::{Api, Error as AccountError},
    migration::{NativeProfile, exists, read},
};
use hyper::Method;
use invid_devices::protection::protect;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, io::Write, path::Path, sync::Arc};

const FILE: &str = "native-servers-sync-v1.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:native-servers-sync:v1";
const PATH: &str = "/voice/bookmarks";
const MAX: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Public {
    pub server_id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

impl Public {
    fn same(&self, other: &Self) -> bool {
        self.host == other.host && self.port == other.port && self.name == other.name
    }
    fn with(&self, revision: &Option<String>) -> Self {
        Self {
            revision: revision.clone(),
            ..self.clone()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Delete {
        server_id: String,
        revision: String,
    },
    /// `revision` is the one last seen, or none for a server new to the account.
    Put(Public),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub steps: Vec<Step>,
    /// The list once every step has succeeded. A `Put` entry's revision is
    /// filled in from the website's answer.
    pub result: Vec<Public>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Conflict;

/// What to send and what the list becomes. Writes nothing itself.
pub(crate) fn plan(local: &[Public], base: &[Public], remote: &[Public]) -> Result<Plan, Conflict> {
    let previous: HashMap<&str, &Public> = base.iter().map(|x| (x.server_id.as_str(), x)).collect();
    let current: HashMap<&str, &Public> = local.iter().map(|x| (x.server_id.as_str(), x)).collect();
    let mut cloud: Vec<&Public> = remote.iter().collect();
    let mut steps = Vec::new();
    let mut result: Vec<Public> = Vec::new();
    // Removed here since the last sync: removed from the account, unless it changed there meanwhile.
    for old in base {
        if current.contains_key(old.server_id.as_str()) {
            continue;
        }
        if let Some(at) = cloud.iter().position(|x| x.server_id == old.server_id) {
            let Some(revision) = old
                .revision
                .clone()
                .filter(|r| cloud[at].revision.as_ref() == Some(r))
            else {
                return Err(Conflict);
            };
            steps.push(Step::Delete {
                server_id: old.server_id.clone(),
                revision,
            });
            cloud.remove(at);
        }
    }
    for item in local {
        let prior = previous.get(item.server_id.as_str()).copied();
        let other = cloud
            .iter()
            .find(|x| x.server_id == item.server_id)
            .copied();
        match (prior, other) {
            // Removed on another device and untouched here: it goes here too.
            (Some(prior), None) => {
                if !item.same(prior) {
                    return Err(Conflict);
                }
            }
            (_, Some(other)) if item.same(other) => result.push(item.with(&other.revision)),
            (prior, Some(other))
                if prior.is_none_or(|p| !item.same(p))
                    && other.revision != prior.and_then(|p| p.revision.clone()) =>
            {
                return Err(Conflict);
            }
            // Unchanged here, renamed elsewhere. A new address there is never
            // given the certificate trusted for the old one.
            (Some(prior), Some(other)) if item.same(prior) => {
                if item.host != other.host || item.port != other.port {
                    return Err(Conflict);
                }
                result.push(Public {
                    name: other.name.clone(),
                    ..item.with(&other.revision)
                });
            }
            (prior, _) => {
                let sent = item.with(&prior.and_then(|p| p.revision.clone()));
                steps.push(Step::Put(sent.clone()));
                result.push(sent);
            }
        }
    }
    for other in cloud {
        if current.contains_key(other.server_id.as_str()) {
            continue;
        }
        if result.len() >= MAX
            || result
                .iter()
                .any(|x| x.host == other.host && x.port == other.port)
        {
            return Err(Conflict);
        }
        result.push(other.clone());
    }
    Ok(Plan { steps, result })
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    account: u64,
    enabled: bool,
    base: Vec<Public>,
}

fn load(root: &Path) -> std::io::Result<Stored> {
    let path = root.join(FILE);
    if !exists(&path)? {
        return Ok(Stored::default());
    }
    let mut sealed = read(&path)?;
    let plain = protect(&mut sealed, &mut DOMAIN.to_vec(), false)?;
    serde_json::from_slice(&plain).map_err(|_| std::io::ErrorKind::InvalidData.into())
}

fn save(root: &Path, stored: &Stored) -> std::io::Result<()> {
    let mut plain = serde_json::to_vec(stored)
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    let sealed = protect(&mut plain, &mut DOMAIN.to_vec(), true)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&sealed)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(FILE)).map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(root)?.sync_all()?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncError {
    /// Nobody is signed in, or the sign-in has expired.
    SignedOut,
    /// A saved server changed here and on another device.
    Conflict,
    /// The setting was saved, but syncing waits for the voice session to end.
    Deferred,
    Network,
    Storage,
    /// The website's answer was not a valid list.
    Invalid,
}

impl From<AccountError> for SyncError {
    fn from(error: AccountError) -> Self {
        match error {
            AccountError::Expired | AccountError::Refused => Self::SignedOut,
            AccountError::Conflict => Self::Conflict,
            AccountError::Storage => Self::Storage,
            AccountError::Invalid => Self::Invalid,
            _ => Self::Network,
        }
    }
}

fn publics(servers: &Servers) -> Vec<Public> {
    servers
        .bookmarks()
        .iter()
        .filter_map(|b| {
            Some(Public {
                server_id: b.server_id.clone()?,
                name: b.name.clone(),
                host: b.host.to_ascii_lowercase(),
                port: b.port.get(),
                revision: None,
            })
        })
        .collect()
}

fn valid(remote: &[Public]) -> bool {
    remote.len() <= MAX
        && remote.iter().all(|x| {
            (16..=64).contains(&x.server_id.len())
                && x.server_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                && x.port != 0
                && !x.name.trim().is_empty()
                && x.name.chars().count() <= 128
                && !x.name.chars().any(char::is_control)
                && x.revision.as_ref().is_some_and(|r| r.len() == 36)
        })
}

impl NativeProfile {
    /// Whether the signed-in account syncs its saved servers. None before
    /// the person has chosen, or with nobody signed in.
    pub(crate) async fn sync_choice(&self) -> Result<Option<bool>, SyncError> {
        let Some(user) = self.remembered().await? else {
            return Ok(None);
        };
        let root = self.root.clone();
        let stored = tokio::task::spawn_blocking(move || load(&root))
            .await
            .map_err(|_| SyncError::Storage)?
            .map_err(|_| SyncError::Storage)?;
        Ok((stored.account == user.id).then_some(stored.enabled))
    }

    /// Record the choice for the signed-in account. Turning it on for a
    /// different account starts from an empty base: nothing is assumed
    /// removed.
    pub(crate) async fn set_sync(&self, enabled: bool) -> Result<(), SyncError> {
        let user = self.remembered().await?.ok_or(SyncError::SignedOut)?;
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let mut stored = load(&root)?;
            if stored.account != user.id {
                stored = Stored {
                    account: user.id,
                    ..Default::default()
                };
            }
            stored.enabled = enabled;
            save(&root, &stored)
        })
        .await
        .map_err(|_| SyncError::Storage)?
        .map_err(|_| SyncError::Storage)
    }

    /// One round. Returns whether the saved list changed. Call only while no
    /// session is open: a session addresses its server by position.
    pub(crate) async fn sync_servers(self: &Arc<Self>, api: &impl Api) -> Result<bool, SyncError> {
        let user = self.remembered().await?.ok_or(SyncError::SignedOut)?;
        let root = self.root.clone();
        let mut stored = tokio::task::spawn_blocking(move || load(&root))
            .await
            .map_err(|_| SyncError::Storage)?
            .map_err(|_| SyncError::Storage)?;
        if stored.account != user.id || !stored.enabled {
            return Ok(false);
        }
        let servers = self.servers();
        let reply = self
            .authorised(api, user.id, Method::GET, PATH.into(), None)
            .await?;
        let remote: Vec<Public> =
            serde_json::from_value(reply["bookmarks"].clone()).map_err(|_| SyncError::Invalid)?;
        if !valid(&remote) {
            return Err(SyncError::Invalid);
        }
        let Plan { steps, mut result } =
            plan(&publics(&servers), &stored.base, &remote).map_err(|_| SyncError::Conflict)?;
        for step in steps {
            match step {
                Step::Delete {
                    server_id,
                    revision,
                } => {
                    self.authorised(
                        api,
                        user.id,
                        Method::DELETE,
                        format!("{PATH}/{server_id}"),
                        Some(json!({ "revision": revision })),
                    )
                    .await?;
                }
                Step::Put(item) => {
                    let body = json!({"serverId":item.server_id,"name":item.name,"host":item.host,
                        "port":item.port,"revision":item.revision.clone().map_or(json!(0), |r| json!(r))});
                    let reply = self
                        .authorised(
                            api,
                            user.id,
                            Method::PUT,
                            format!("{PATH}/{}", item.server_id),
                            Some(body),
                        )
                        .await?;
                    let revision = reply["revision"]
                        .as_str()
                        .filter(|r| r.len() == 36)
                        .ok_or(SyncError::Invalid)?;
                    if let Some(entry) = result.iter_mut().find(|x| x.server_id == item.server_id) {
                        entry.revision = Some(revision.to_owned());
                    }
                }
            }
        }
        // Changed here while the website was asked: the next round settles it.
        if !Arc::ptr_eq(&servers, &self.servers()) {
            return Ok(false);
        }
        let next = servers
            .synced(result.iter().map(|x| {
                (
                    x.server_id.as_str(),
                    x.name.as_str(),
                    x.host.as_str(),
                    x.port,
                )
            }))
            .map_err(|_| SyncError::Invalid)?;
        let changed = next.to_json() != servers.to_json();
        stored.base = result;
        let profile = self.clone();
        tokio::task::spawn_blocking(move || {
            if changed {
                profile.replace_servers(next)?;
            }
            save(&profile.root, &stored)
        })
        .await
        .map_err(|_| SyncError::Storage)?
        .map_err(|_| SyncError::Storage)?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, host: &str, revision: Option<&str>) -> Public {
        Public {
            server_id: id.into(),
            name: name.into(),
            host: host.into(),
            port: 9987,
            revision: revision.map(str::to_owned),
        }
    }

    #[test]
    fn first_sync_uploads_and_takes_servers_from_other_devices() {
        let home = entry("home", "Home", "home.example", None);
        let work = entry("work", "Work", "work.example", Some("w1"));
        let plan = plan(
            std::slice::from_ref(&home),
            &[],
            std::slice::from_ref(&work),
        )
        .unwrap();
        assert_eq!(plan.steps, [Step::Put(home.clone())]);
        assert_eq!(plan.result, [home, work]);
    }

    #[test]
    fn removals_travel_both_ways() {
        let home = entry("home", "Home", "home.example", Some("h1"));
        let work = entry("work", "Work", "work.example", Some("w1"));
        let base = [home.clone(), work.clone()];
        // Removed here: deleted from the account with the revision last seen.
        let here = plan(std::slice::from_ref(&work), &base, &base).unwrap();
        assert_eq!(
            here.steps,
            [Step::Delete {
                server_id: "home".into(),
                revision: "h1".into()
            }]
        );
        assert_eq!(here.result, std::slice::from_ref(&work));
        // Removed elsewhere and untouched here: removed here, not uploaded again.
        let there = plan(&base, &base, std::slice::from_ref(&work)).unwrap();
        assert!(there.steps.is_empty());
        assert_eq!(there.result, std::slice::from_ref(&work));
        // Changed on the account since: the removal waits for the person.
        let newer = [
            entry("home", "House", "home.example", Some("h2")),
            work.clone(),
        ];
        assert_eq!(
            plan(std::slice::from_ref(&work), &base, &newer),
            Err(Conflict)
        );
    }

    #[test]
    fn rebuilt_server_replaces_its_old_entry() {
        let base = [entry("old", "Home", "home.example", Some("h1"))];
        let rebuilt = entry("new", "Home", "home.example", None);
        let plan = plan(std::slice::from_ref(&rebuilt), &base, &base).unwrap();
        assert_eq!(
            plan.steps,
            [
                Step::Delete {
                    server_id: "old".into(),
                    revision: "h1".into()
                },
                Step::Put(rebuilt.clone())
            ]
        );
        assert_eq!(plan.result, [rebuilt]);
    }

    #[test]
    fn renames_merge_and_double_changes_conflict() {
        let base = [entry("home", "Home", "home.example", Some("h1"))];
        let renamed = [entry("home", "House", "home.example", Some("h2"))];
        let taken = plan(&base, &base, &renamed).unwrap();
        assert!(taken.steps.is_empty());
        assert_eq!(taken.result, renamed);
        // Renamed here only: sent with the revision last seen.
        let mine = entry("home", "Den", "home.example", None);
        let sent = plan(std::slice::from_ref(&mine), &base, &base).unwrap();
        assert_eq!(sent.steps, [Step::Put(mine.with(&Some("h1".into())))]);
        // Renamed on both, or moved to another address there: left alone.
        assert_eq!(
            plan(std::slice::from_ref(&mine), &base, &renamed),
            Err(Conflict)
        );
        let moved = [entry("home", "Home", "other.example", Some("h2"))];
        assert_eq!(plan(&base, &base, &moved), Err(Conflict));
    }

    #[test]
    fn limits_and_shared_addresses_conflict() {
        let many: Vec<_> = (0..20)
            .map(|n| entry(&format!("s{n}"), "S", &format!("s{n}.example"), Some("r")))
            .collect();
        let mut remote = many.clone();
        remote.push(entry("extra", "Extra", "extra.example", Some("e1")));
        assert_eq!(plan(&many, &many, &remote), Err(Conflict));
        let home = entry("home", "Home", "home.example", None);
        let clash = [entry("other", "Other", "home.example", Some("o1"))];
        assert_eq!(
            plan(std::slice::from_ref(&home), &[], &clash),
            Err(Conflict)
        );
    }

    /// The website's side of the contract in docs/voice/bookmark-sync.md.
    struct Site {
        rows: std::sync::Mutex<Vec<Public>>,
        log: std::sync::Mutex<Vec<String>>,
    }
    impl Api for Site {
        async fn post(
            &self,
            path: &'static str,
            _: serde_json::Value,
            _: Option<&str>,
        ) -> Result<serde_json::Value, AccountError> {
            assert_eq!(path, "/auth/refresh");
            Ok(json!({"accessToken":"access","refreshToken":"next"}))
        }
        async fn call(
            &self,
            method: Method,
            path: String,
            body: Option<serde_json::Value>,
            access: &str,
        ) -> Result<serde_json::Value, AccountError> {
            assert_eq!(access, "access");
            let mut rows = self.rows.lock().unwrap();
            if method == Method::GET {
                return Ok(json!({"success":true,"bookmarks":*rows}));
            }
            let id = path.rsplit('/').next().unwrap().to_owned();
            let body = body.unwrap();
            self.log.lock().unwrap().push(format!("{method} {id}"));
            let at = rows.iter().position(|x| x.server_id == id);
            let seen = at.map_or(json!(0), |at| json!(rows[at].revision));
            if body["revision"] != seen {
                return Err(AccountError::Conflict);
            }
            if method == Method::DELETE {
                rows.remove(at.unwrap());
                return Ok(json!({"success":true,"deleted":true}));
            }
            // Trust never crosses the API.
            assert!(body.get("pin").is_none() && body.get("startup").is_none());
            let revision = format!("{:036}", self.log.lock().unwrap().len());
            let row = Public {
                server_id: id,
                name: body["name"].as_str().unwrap().into(),
                host: body["host"].as_str().unwrap().into(),
                port: body["port"].as_u64().unwrap() as u16,
                revision: Some(revision.clone()),
            };
            match at {
                Some(at) => rows[at] = row,
                None => rows.push(row),
            }
            Ok(json!({"success":true,"revision":revision}))
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn account_sync_round_trip() {
        use invid_engine::handoff;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let saved = json!([{"host":"home.example","port":9987,"name":"Home","startup":true,
            "pin":"AB:".repeat(32).trim_end_matches(':'),"serverId":"home-server-id-0001"},
            {"host":"lan","port":9000,"name":"No identity yet"}]);
        let mut source = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{
            "invid.session":json!({"user":{"id":7,"username":"Sam"},"refreshToken":"first"}).to_string(),
            "invid.voice.servers":saved.to_string()},"records":[],"packs":[]}))
        .unwrap();
        std::fs::write(
            root.join(handoff::FILE),
            handoff::seal(&mut source).unwrap().as_slice(),
        )
        .unwrap();
        let profile = Arc::new(NativeProfile::open(root).unwrap());
        // A live session may hold the server-list position while the person
        // changes their choice. Persist both choices without rearranging it.
        let discovery = profile.discovery().unwrap();
        let held = discovery.hold();
        let before = profile.servers();
        assert_eq!(discovery.sync(Some(true)).await, Err(SyncError::Deferred));
        assert_eq!(profile.sync_choice().await, Ok(Some(true)));
        assert_eq!(discovery.sync(Some(false)).await, Ok(false));
        assert_eq!(profile.sync_choice().await, Ok(Some(false)));
        assert!(Arc::ptr_eq(&before, &profile.servers()));
        drop(held);
        tokio::task::spawn_blocking(move || drop(discovery))
            .await
            .unwrap();
        // Reset the choice so the rest of this test exercises first sync.
        let sync_root = profile.root.clone();
        tokio::task::spawn_blocking(move || std::fs::remove_file(sync_root.join(FILE)))
            .await
            .unwrap()
            .unwrap();
        let site = Site {
            rows: vec![entry(
                "work-server-id-0001",
                "Work",
                "work.example",
                Some(&"w".repeat(36)),
            )]
            .into(),
            log: Default::default(),
        };
        // Nothing is sent before the person chooses.
        assert_eq!(profile.sync_choice().await, Ok(None));
        assert_eq!(profile.sync_servers(&site).await, Ok(false));
        assert!(site.log.lock().unwrap().is_empty());
        profile.set_sync(true).await.unwrap();
        assert_eq!(profile.sync_servers(&site).await, Ok(true));
        assert_eq!(*site.log.lock().unwrap(), ["PUT home-server-id-0001"]);
        assert_eq!(profile.server_names(), ["Home", "No identity yet", "Work"]);
        let servers = profile.servers();
        assert_eq!(servers.bookmarks()[0].pin, Some([0xab; 32]));
        assert!(servers.bookmarks()[0].startup);
        assert!(servers.bookmarks()[2].pin.is_none());
        // Settled: another round changes nothing.
        assert_eq!(profile.sync_servers(&site).await, Ok(false));
        assert_eq!(site.log.lock().unwrap().len(), 1);
        // A removal here reaches the account; one made there reaches here.
        profile
            .replace_servers(profile.servers().without(0).unwrap())
            .unwrap();
        site.rows
            .lock()
            .unwrap()
            .retain(|x| x.server_id != "work-server-id-0001");
        assert_eq!(profile.sync_servers(&site).await, Ok(true));
        assert_eq!(site.log.lock().unwrap()[1], "DELETE home-server-id-0001");
        assert!(site.rows.lock().unwrap().is_empty());
        assert_eq!(profile.server_names(), ["No identity yet"]);
        // A server added here has no identity, so it waits; once its first
        // connection is trusted it is uploaded like any other new server.
        profile.add_server("new.example:9000", "New").unwrap();
        assert_eq!(profile.sync_servers(&site).await, Ok(false));
        assert_eq!(site.log.lock().unwrap().len(), 2);
        let index = profile.server_names().len() - 1;
        profile
            .replace_servers(
                profile
                    .servers()
                    .trusted(index, [7; 32], "new-server-id-00001", "New")
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(profile.sync_servers(&site).await, Ok(false));
        assert_eq!(site.log.lock().unwrap()[2], "PUT new-server-id-00001");
        drop(profile);
        // The choice and the last synced list survive a restart.
        let profile = Arc::new(NativeProfile::open(root).unwrap());
        assert_eq!(profile.sync_choice().await, Ok(Some(true)));
        assert_eq!(profile.sync_servers(&site).await, Ok(false));
        assert_eq!(site.log.lock().unwrap().len(), 3);
    }
}
