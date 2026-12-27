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
    /// What to remember as last synced: `result`, except that a server in
    /// conflict keeps the copy last synced, so the next round sees it again.
    pub base: Vec<Public>,
    /// Servers changed on both sides, waiting for the person to choose.
    pub conflicts: Vec<Conflict>,
    /// Servers from another device that would not fit here (the list is
    /// full, or the address is saved here under another identity).
    pub skipped: usize,
}

/// A server changed here and on another device since the last sync. Either
/// side may have removed it. Nothing is sent or overwritten until the person
/// chooses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub server_id: String,
    /// This computer's copy; none if it was removed here.
    pub here: Option<Side>,
    /// The account's copy; none if another device removed it.
    pub there: Option<Side>,
    /// The account's revision when this was found: a choice made against
    /// another revision is dropped, and the person is asked again.
    #[serde(default)]
    pub revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub name: String,
    pub host: String,
    pub port: u16,
}

impl From<&Public> for Side {
    fn from(p: &Public) -> Self {
        Self {
            name: p.name.clone(),
            host: p.host.clone(),
            port: p.port,
        }
    }
}

/// What the person chose for a conflict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub server_id: String,
    /// Keep this computer's copy (or removal) over the account's.
    pub keep_here: bool,
    /// The account's revision the choice was made against.
    pub revision: Option<String>,
}

/// What to send and what the list becomes. Writes nothing itself. A server
/// changed on both sides is left as it is on each and reported, unless
/// `choices` settles it.
pub(crate) fn plan(
    local: &[Public],
    base: &[Public],
    remote: &[Public],
    choices: &[Choice],
) -> Plan {
    let previous: HashMap<&str, &Public> = base.iter().map(|x| (x.server_id.as_str(), x)).collect();
    let current: HashMap<&str, &Public> = local.iter().map(|x| (x.server_id.as_str(), x)).collect();
    let mut cloud: Vec<&Public> = remote.iter().collect();
    let mut steps = Vec::new();
    let mut result: Vec<Public> = Vec::new();
    let mut kept: Vec<Public> = Vec::new();
    let mut conflicts = Vec::new();
    let chosen = |id: &str, revision: &Option<String>| {
        choices
            .iter()
            .find(|c| c.server_id == id && c.revision == *revision)
            .map(|c| c.keep_here)
    };
    // Removed here since the last sync: removed from the account, unless it changed there meanwhile.
    for old in base {
        if current.contains_key(old.server_id.as_str()) {
            continue;
        }
        let Some(at) = cloud.iter().position(|x| x.server_id == old.server_id) else {
            continue;
        };
        let other = cloud.remove(at);
        let unchanged = old.revision.is_some() && old.revision == other.revision;
        match (unchanged, chosen(&old.server_id, &other.revision)) {
            (true, _) | (false, Some(true)) => steps.push(Step::Delete {
                server_id: old.server_id.clone(),
                revision: other.revision.clone().unwrap_or_default(),
            }),
            // Keep it: the account's copy comes back here.
            (false, Some(false)) => result.push(other.clone()),
            (false, None) => {
                kept.push(old.clone());
                conflicts.push(Conflict {
                    server_id: old.server_id.clone(),
                    here: None,
                    there: Some(other.into()),
                    revision: other.revision.clone(),
                });
            }
        }
    }
    for item in local {
        let prior = previous.get(item.server_id.as_str()).copied();
        let other = cloud
            .iter()
            .find(|x| x.server_id == item.server_id)
            .copied();
        let changed_here = prior.is_none_or(|p| !item.same(p));
        let last = prior.and_then(|p| p.revision.clone());
        match (prior, other) {
            // Removed on another device.
            (Some(_), None) if !changed_here => {}
            (Some(prior), None) => match chosen(&item.server_id, &None) {
                // Keep it: sent to the account again as new.
                Some(true) => {
                    let sent = item.with(&None);
                    steps.push(Step::Put(sent.clone()));
                    result.push(sent);
                }
                Some(false) => {}
                None => {
                    result.push(item.with(&last));
                    kept.push(prior.clone());
                    conflicts.push(Conflict {
                        server_id: item.server_id.clone(),
                        here: Some(item.into()),
                        there: None,
                        revision: None,
                    });
                }
            },
            (_, Some(other)) if item.same(other) => result.push(item.with(&other.revision)),
            // Unchanged here, renamed elsewhere.
            (Some(_), Some(other))
                if !changed_here && item.host == other.host && item.port == other.port =>
            {
                result.push(Public {
                    name: other.name.clone(),
                    ..item.with(&other.revision)
                });
            }
            // Changed on both sides, or moved to another address there (never
            // taken without asking, as a new address is not the one trusted).
            (prior, Some(other)) if !changed_here || other.revision != last => {
                match chosen(&item.server_id, &other.revision) {
                    Some(true) => {
                        let sent = item.with(&other.revision);
                        steps.push(Step::Put(sent.clone()));
                        result.push(sent);
                    }
                    Some(false) => result.push(other.clone()),
                    None => {
                        result.push(item.with(&last));
                        if let Some(prior) = prior {
                            kept.push(prior.clone());
                        }
                        conflicts.push(Conflict {
                            server_id: item.server_id.clone(),
                            here: Some(item.into()),
                            there: Some(other.into()),
                            revision: other.revision.clone(),
                        });
                    }
                }
            }
            (_, _) => {
                let sent = item.with(&last);
                steps.push(Step::Put(sent.clone()));
                result.push(sent);
            }
        }
    }
    let mut skipped = 0;
    for other in cloud {
        if current.contains_key(other.server_id.as_str())
            || result.iter().any(|x| x.server_id == other.server_id)
        {
            continue;
        }
        if result.len() >= MAX
            || result
                .iter()
                .any(|x| x.host == other.host && x.port == other.port)
        {
            skipped += 1;
            continue;
        }
        result.push(other.clone());
    }
    let mut base: Vec<Public> = result
        .iter()
        .filter(|x| {
            !conflicts
                .iter()
                .any(|c: &Conflict| c.server_id == x.server_id)
        })
        .cloned()
        .collect();
    base.extend(kept);
    Plan {
        steps,
        result,
        base,
        conflicts,
        skipped,
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    account: u64,
    enabled: bool,
    base: Vec<Public>,
    /// Waiting for the person to choose.
    #[serde(default)]
    conflicts: Vec<Conflict>,
    /// Chosen, to apply on the next round.
    #[serde(default)]
    choices: Vec<Choice>,
    /// Servers from another device that did not fit on the last round.
    #[serde(default)]
    skipped: usize,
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
    /// The account refused a change made since it was read: another device
    /// wrote at the same moment. The next round settles it.
    Conflict,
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

/// Leaves out servers new here that no longer fit beside the connected ones
/// that stay: more than the list holds, or at the same address. They arrive
/// in a later round. Says how many.
fn make_room(servers: &Servers, result: &mut Vec<Public>, base: &mut Vec<Public>) -> usize {
    let here = |x: &Public| {
        (servers.bookmarks().iter()).any(|b| b.server_id.as_deref() == Some(x.server_id.as_str()))
    };
    let mut left_out: Vec<String> = Vec::new();
    for (i, x) in result.iter().enumerate() {
        let clash = |(j, other): (usize, &Public)| {
            i != j && here(other) && other.host == x.host && other.port == x.port
        };
        if !here(x) && result.iter().enumerate().any(clash) {
            left_out.push(x.server_id.clone());
        }
    }
    // Those without an identity stay in the list too, beside the result.
    let own = servers
        .bookmarks()
        .iter()
        .filter(|b| b.server_id.is_none())
        .count();
    for x in result.iter().rev().filter(|x| !here(x)) {
        if result.len() + own - left_out.len() <= MAX {
            break;
        }
        if !left_out.contains(&x.server_id) {
            left_out.push(x.server_id.clone());
        }
    }
    for list in [result, base] {
        list.retain(|x| !left_out.contains(&x.server_id));
    }
    left_out.len()
}

/// What the last round left for the person: conflicts to settle, and how
/// many servers from another device did not fit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    pub conflicts: Vec<Conflict>,
    pub skipped: usize,
}

impl NativeProfile {
    /// The conflicts the last round found, less those already chosen.
    pub fn sync_pending(&self) -> Pending {
        match load(&self.root) {
            Ok(stored) => Pending {
                conflicts: stored
                    .conflicts
                    .into_iter()
                    .filter(|c| !stored.choices.iter().any(|x| x.server_id == c.server_id))
                    .collect(),
                skipped: stored.skipped,
            },
            Err(_) => Pending::default(),
        }
    }

    /// Settle a conflict on the next round: keep this computer's copy (or
    /// its removal), or take the account's.
    pub fn choose(&self, server_id: &str, keep_here: bool) -> std::io::Result<()> {
        let mut stored = load(&self.root)?;
        let Some(conflict) = stored.conflicts.iter().find(|c| c.server_id == server_id) else {
            return Ok(());
        };
        let choice = Choice {
            server_id: server_id.to_owned(),
            keep_here,
            revision: conflict.revision.clone(),
        };
        stored.choices.retain(|c| c.server_id != server_id);
        stored.choices.push(choice);
        save(&self.root, &stored)
    }

    /// One round. `connected` are the addresses with a session: a bookmark
    /// of theirs that was removed on another device stays until it ends
    /// (`NativeProfile::kept_open` lists them).
    pub(crate) async fn sync_servers(
        self: &Arc<Self>,
        api: &impl Api,
        connected: impl FnOnce() -> Vec<String>,
    ) -> Result<bool, SyncError> {
        let user = self.remembered().await?.ok_or(SyncError::SignedOut)?;
        let root = self.root.clone();
        let mut stored = tokio::task::spawn_blocking(move || load(&root))
            .await
            .map_err(|_| SyncError::Storage)?
            .map_err(|_| SyncError::Storage)?;
        if stored.account != user.id || !stored.enabled {
            // Merge both copies on first sync or after the old opt-out.
            stored = Stored {
                account: user.id,
                enabled: true,
                ..Default::default()
            };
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
        let Plan {
            steps,
            mut result,
            mut base,
            conflicts,
            mut skipped,
        } = plan(&publics(&servers), &stored.base, &remote, &stored.choices);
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
                    if let Some(entry) = base.iter_mut().find(|x| x.server_id == item.server_id) {
                        entry.revision = Some(revision.to_owned());
                    }
                }
            }
        }
        // Changed here while the website was asked: the next round settles it.
        if !Arc::ptr_eq(&servers, &self.servers()) {
            return Ok(false);
        }
        let mut kept_open = Vec::new();
        for address in connected() {
            if let Some(bookmark) = servers
                .at(&address)
                .and_then(|i| servers.bookmarks().get(i))
                && let Some(id) = &bookmark.server_id
                && !result.iter().any(|server| server.server_id == *id)
                && let Some(previous) = stored.base.iter().find(|server| server.server_id == *id)
            {
                kept_open.push(address);
                // Keep the old sync base too, so the next pass doesn't re-upload it.
                result.push(previous.clone());
                base.push(previous.clone());
            }
        }
        if !kept_open.is_empty() {
            skipped += make_room(&servers, &mut result, &mut base);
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
        let changed = next.to_json() != servers.to_json()
            || stored.conflicts != conflicts
            || stored.skipped != skipped;
        stored.base = base;
        stored.conflicts = conflicts;
        stored.choices.clear();
        stored.skipped = skipped;
        let profile = self.clone();
        let replace = next.to_json() != servers.to_json();
        tokio::task::spawn_blocking(move || {
            if replace {
                // Those removed on another device go with their saved logs.
                let gone: Vec<String> = (servers.bookmarks().iter())
                    .filter_map(|b| b.server_id.clone())
                    .filter(|id| {
                        !(next.bookmarks().iter()).any(|b| b.server_id.as_ref() == Some(id))
                    })
                    .collect();
                profile.replace_servers(next)?;
                for id in &gone {
                    profile.forget_server_log(id);
                }
            }
            save(&profile.root, &stored)
        })
        .await
        .map_err(|_| SyncError::Storage)?
        .map_err(|_| SyncError::Storage)?;
        *self.kept_open.lock().unwrap_or_else(|p| p.into_inner()) = kept_open;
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
            &[],
        );
        assert_eq!(plan.steps, [Step::Put(home.clone())]);
        assert_eq!(plan.result, [home, work]);
    }

    #[test]
    fn a_connected_server_that_stays_pushes_new_ones_out_and_nothing_else() {
        let servers = Servers::read(
            br#"[{"host":"old","port":9987,"name":"Old","serverId":"old"},
                {"host":"two","port":9987,"name":"Two","serverId":"two"},
                {"host":"own","port":9987,"name":"No identity"}]"#,
            None,
        )
        .unwrap();
        // Rebuilt at the address of one that stays, and enough new ones to
        // fill the list.
        let mut result = vec![entry("two", "Two", "two", Some("t1"))];
        result.push(entry("rebuilt", "Old", "old", Some("r1")));
        result.extend((0..17).map(|n| entry(&format!("n{n}"), "New", &format!("n{n}"), Some("n"))));
        result.push(entry("old", "Old", "old", Some("o1")));
        let mut base = result.clone();
        assert_eq!(make_room(&servers, &mut result, &mut base), 1);
        assert_eq!((result.len(), result == base), (19, true));
        assert!(!result.iter().any(|x| x.server_id == "rebuilt"));
        result.insert(1, entry("more", "New", "more", Some("n")));
        assert_eq!(make_room(&servers, &mut result, &mut base), 1);
        assert_eq!((result.len(), base.len()), (19, 18));
        assert!(!result.iter().any(|x| x.server_id == "n16"));
        for kept in ["old", "two", "more"] {
            assert!(result.iter().any(|x| x.server_id == kept), "{kept}");
        }
    }

    #[test]
    fn removals_travel_both_ways() {
        let home = entry("home", "Home", "home.example", Some("h1"));
        let work = entry("work", "Work", "work.example", Some("w1"));
        let base = [home.clone(), work.clone()];
        // Removed here: deleted from the account with the revision last seen.
        let here = plan(std::slice::from_ref(&work), &base, &base, &[]);
        assert_eq!(
            here.steps,
            [Step::Delete {
                server_id: "home".into(),
                revision: "h1".into()
            }]
        );
        assert_eq!(here.result, std::slice::from_ref(&work));
        // Removed elsewhere and untouched here: removed here, not uploaded again.
        let there = plan(&base, &base, std::slice::from_ref(&work), &[]);
        assert!(there.steps.is_empty());
        assert_eq!(there.result, std::slice::from_ref(&work));
        // Changed on the account since: the removal waits for the person.
        let newer = [
            entry("home", "House", "home.example", Some("h2")),
            work.clone(),
        ];
        let waits = plan(std::slice::from_ref(&work), &base, &newer, &[]);
        assert!(waits.steps.is_empty());
        assert_eq!(waits.result, std::slice::from_ref(&work));
        assert_eq!(waits.conflicts.len(), 1);
        assert_eq!(waits.conflicts[0].here, None);
        assert_eq!(waits.conflicts[0].there.as_ref().unwrap().name, "House");
        // The old base is kept, so the next round asks again.
        assert!(waits.base.contains(&base[0]));
    }

    #[test]
    fn rebuilt_server_replaces_its_old_entry() {
        let base = [entry("old", "Home", "home.example", Some("h1"))];
        let rebuilt = entry("new", "Home", "home.example", None);
        let plan = plan(std::slice::from_ref(&rebuilt), &base, &base, &[]);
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
        let taken = plan(&base, &base, &renamed, &[]);
        assert!(taken.steps.is_empty());
        assert_eq!(taken.result, renamed);
        // Renamed here only: sent with the revision last seen.
        let mine = entry("home", "Den", "home.example", None);
        let sent = plan(std::slice::from_ref(&mine), &base, &base, &[]);
        assert_eq!(sent.steps, [Step::Put(mine.with(&Some("h1".into())))]);
        // Renamed on both, or moved to another address there: left alone.
        let both = plan(std::slice::from_ref(&mine), &base, &renamed, &[]);
        assert!(both.steps.is_empty());
        assert_eq!(both.result, [mine.with(&Some("h1".into()))]);
        assert_eq!(both.conflicts.len(), 1);
        let moved = [entry("home", "Home", "other.example", Some("h2"))];
        let asked = plan(&base, &base, &moved, &[]);
        assert_eq!(asked.result, base);
        assert_eq!(
            asked.conflicts[0].there.as_ref().unwrap().host,
            "other.example"
        );
    }

    #[test]
    fn a_conflict_waits_while_the_others_sync() {
        let home = entry("home", "Home", "home.example", Some("h1"));
        let work = entry("work", "Work", "work.example", Some("w1"));
        let base = [home.clone(), work.clone()];
        let mine = [
            entry("home", "Den", "home.example", None),
            entry("work", "Office", "work.example", None),
        ];
        let remote = [
            entry("home", "House", "home.example", Some("h2")),
            work.clone(),
        ];
        let plan = plan(&mine, &base, &remote, &[]);
        // Work's rename is sent; Home waits.
        assert_eq!(plan.steps, [Step::Put(mine[1].with(&Some("w1".into())))]);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].server_id, "home");
        assert_eq!(plan.conflicts[0].revision.as_deref(), Some("h2"));
    }

    #[test]
    fn a_choice_settles_its_conflict() {
        let base = [entry("home", "Home", "home.example", Some("h1"))];
        let mine = entry("home", "Den", "home.example", None);
        let remote = [entry("home", "House", "home.example", Some("h2"))];
        let choose = |keep_here: bool, revision: &str| {
            [Choice {
                server_id: "home".into(),
                keep_here,
                revision: Some(revision.into()),
            }]
        };
        // This computer's: sent over the account's revision.
        let kept = plan(
            std::slice::from_ref(&mine),
            &base,
            &remote,
            &choose(true, "h2"),
        );
        assert_eq!(kept.steps, [Step::Put(mine.with(&Some("h2".into())))]);
        assert!(kept.conflicts.is_empty());
        // The other device's: taken here, nothing sent.
        let taken = plan(
            std::slice::from_ref(&mine),
            &base,
            &remote,
            &choose(false, "h2"),
        );
        assert!(taken.steps.is_empty());
        assert_eq!(taken.result, remote);
        // Chosen against an older revision: asked again.
        let stale = plan(
            std::slice::from_ref(&mine),
            &base,
            &remote,
            &choose(true, "h1"),
        );
        assert_eq!(stale.conflicts.len(), 1);
        // Removed here, changed there: Remove it deletes, Keep it brings it back.
        let gone = plan(&[], &base, &remote, &choose(true, "h2"));
        assert_eq!(
            gone.steps,
            [Step::Delete {
                server_id: "home".into(),
                revision: "h2".into()
            }]
        );
        let back = plan(&[], &base, &remote, &choose(false, "h2"));
        assert_eq!(back.result, remote);
        // Changed here, removed there: Keep it sends it as new.
        let none = |keep_here| {
            [Choice {
                server_id: "home".into(),
                keep_here,
                revision: None,
            }]
        };
        let asked = plan(std::slice::from_ref(&mine), &base, &[], &[]);
        assert_eq!(asked.conflicts[0].there, None);
        let resent = plan(std::slice::from_ref(&mine), &base, &[], &none(true));
        assert_eq!(resent.steps, [Step::Put(mine.clone())]);
        let dropped = plan(std::slice::from_ref(&mine), &base, &[], &none(false));
        assert!(dropped.result.is_empty() && dropped.steps.is_empty());
    }

    #[test]
    fn servers_that_do_not_fit_are_skipped() {
        let many: Vec<_> = (0..20)
            .map(|n| entry(&format!("s{n}"), "S", &format!("s{n}.example"), Some("r")))
            .collect();
        let mut remote = many.clone();
        remote.push(entry("extra", "Extra", "extra.example", Some("e1")));
        let full = plan(&many, &many, &remote, &[]);
        assert_eq!((full.result.len(), full.skipped), (20, 1));
        let home = entry("home", "Home", "home.example", None);
        let clash = [entry("other", "Other", "home.example", Some("o1"))];
        let shared = plan(std::slice::from_ref(&home), &[], &clash, &[]);
        assert_eq!(shared.skipped, 1);
        assert_eq!(shared.result, [home]);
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
            assert!(!body.to_string().contains("hush"));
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
        // A voice session can hold its slot throughout bookmark sync.
        let discovery = profile.discovery().unwrap();
        let held = discovery.hold("work.example:9987");
        // An old opt-out must merge on upgrade without treating entries as deleted.
        let sync_root = profile.root.clone();
        tokio::task::spawn_blocking(move || save(&sync_root, &Stored::default()))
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
        // A saved password stays here.
        (profile.keep_password("home.example:9987", 7, Some("home-server-id-0001"), "hush"))
            .unwrap();
        assert_eq!(profile.sync_servers(&site, Vec::new).await, Ok(true));
        assert_eq!(*site.log.lock().unwrap(), ["PUT home-server-id-0001"]);
        assert_eq!(profile.server_names(), ["Home", "No identity yet", "Work"]);
        let servers = profile.servers();
        assert_eq!(servers.bookmarks()[0].pin, Some([0xab; 32]));
        assert!(servers.bookmarks()[0].startup);
        assert!(servers.bookmarks()[2].pin.is_none());
        // Settled: another round changes nothing.
        assert_eq!(profile.sync_servers(&site, Vec::new).await, Ok(false));
        assert_eq!(site.log.lock().unwrap().len(), 1);
        // A removal here reaches the account; one made there reaches here.
        profile
            .replace_servers(profile.servers().without(0).unwrap())
            .unwrap();
        site.rows
            .lock()
            .unwrap()
            .retain(|x| x.server_id != "work-server-id-0001");
        let active = || vec!["lan:9000".to_owned(), "work.example:9987".to_owned()];
        assert_eq!(profile.sync_servers(&site, active).await, Ok(false));
        assert_eq!(*profile.kept_open.lock().unwrap(), ["work.example:9987"]);
        assert_eq!(site.log.lock().unwrap()[1], "DELETE home-server-id-0001");
        assert!(site.rows.lock().unwrap().is_empty());
        assert_eq!(profile.server_names(), ["No identity yet", "Work"]);
        assert_eq!(profile.sync_servers(&site, active).await, Ok(false));
        assert_eq!(site.log.lock().unwrap().len(), 2);
        drop(held);
        tokio::task::spawn_blocking(move || drop(discovery))
            .await
            .unwrap();
        assert_eq!(profile.sync_servers(&site, Vec::new).await, Ok(true));
        assert_eq!(profile.server_names(), ["No identity yet"]);
        // A server added here has no identity, so it waits; once its first
        // connection is trusted it is uploaded like any other new server.
        profile.add_server("new.example:9000", "New").unwrap();
        assert_eq!(profile.sync_servers(&site, Vec::new).await, Ok(false));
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
        assert_eq!(profile.sync_servers(&site, Vec::new).await, Ok(false));
        assert_eq!(site.log.lock().unwrap()[2], "PUT new-server-id-00001");
        drop(profile);
        // The last synced list survives a restart.
        let profile = Arc::new(NativeProfile::open(root).unwrap());
        assert_eq!(profile.sync_servers(&site, Vec::new).await, Ok(false));
        assert_eq!(site.log.lock().unwrap().len(), 3);
    }
}
