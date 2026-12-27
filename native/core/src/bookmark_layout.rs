//! How bookmarks are arranged on this computer: folders, order, collapsed
//! folders, the bookmark last selected, each one's default channel and the
//! channels last seen on it. None of it syncs. It lives in its own sealed
//! file, so the bookmark list keeps the format older versions read.
//!
//! Entries are keyed by a bookmark's address (`host:port`). An address
//! without an entry is a loose bookmark at the end; an entry whose address
//! is no longer saved is dropped when the layout is next arranged.
use crate::migration::{NativeProfile, exists, read};
use invid_devices::protection::protect;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Write, path::Path};

const FILE: &str = "native-bookmark-layout-v1.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:native-bookmark-layout:v1";
/// The longest folder name, in characters.
pub const MAX_FOLDER_NAME: usize = 64;
const MAX_FOLDERS: usize = 32;
/// The most channels remembered for a server's default-channel picker.
const MAX_SEEN: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    /// Folders, in order.
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Bookmarks, in order, with their folder.
    #[serde(default)]
    pub places: Vec<Place>,
    /// The channel to join on connecting, by address.
    #[serde(default)]
    pub channels: HashMap<String, Channel>,
    /// The channels seen the last time each server was connected, by address.
    #[serde(default)]
    pub seen: HashMap<String, Vec<Channel>>,
    /// The bookmark last selected in the manager.
    #[serde(default)]
    pub selected: Option<String>,
    /// The bookmarks whose "Stay connected" is off. Every other one is
    /// connected for as long as the app runs, a new one too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apart: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub address: String,
    #[serde(default)]
    pub folder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
}

/// Bookmarks arranged for the manager and the server menu, as positions in
/// the bookmark list: folders first, in order, then loose bookmarks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub folders: Vec<(Folder, Vec<usize>)>,
    pub loose: Vec<usize>,
}

impl Tree {
    /// Every bookmark in the order shown.
    pub fn order(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self.folders.iter().flat_map(|(_, i)| i.clone()).collect();
        out.extend(&self.loose);
        out
    }
}

/// Why a folder name was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Blank,
    TooLong,
    Taken,
}

/// Where a moved bookmark or folder goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    /// Before this bookmark, in its folder (or loose).
    Before(String),
    /// Last in this folder, or last of the loose ones.
    End(Option<String>),
}

impl Layout {
    /// The bookmarks at `addresses` (the list's order) arranged: folders in
    /// their order, each bookmark where it was placed; new ones loose at the
    /// end; places of addresses no longer saved left out.
    pub fn tree(&self, addresses: &[String]) -> Tree {
        let index = |a: &str| addresses.iter().position(|x| x == a);
        let mut tree = Tree {
            folders: self
                .folders
                .iter()
                .map(|f| (f.clone(), Vec::new()))
                .collect(),
            loose: Vec::new(),
        };
        let mut placed = vec![false; addresses.len()];
        for place in &self.places {
            let Some(i) = index(&place.address) else {
                continue;
            };
            if placed[i] {
                continue;
            }
            placed[i] = true;
            match place
                .folder
                .as_ref()
                .and_then(|id| tree.folders.iter_mut().find(|(f, _)| &f.id == id))
            {
                Some((_, items)) => items.push(i),
                None => tree.loose.push(i),
            }
        }
        tree.loose
            .extend((0..addresses.len()).filter(|i| !placed[*i]));
        tree
    }

    /// The layout with only the addresses still saved, every one placed, in
    /// the order shown. What gets saved.
    pub fn arranged(&self, addresses: &[String]) -> Self {
        let tree = self.tree(addresses);
        let mut places = Vec::new();
        for (folder, items) in &tree.folders {
            places.extend(items.iter().map(|i| Place {
                address: addresses[*i].clone(),
                folder: Some(folder.id.clone()),
            }));
        }
        places.extend(tree.loose.iter().map(|i| Place {
            address: addresses[*i].clone(),
            folder: None,
        }));
        let kept = |a: &String| addresses.contains(a);
        Self {
            folders: self.folders.clone(),
            places,
            channels: self
                .channels
                .iter()
                .filter(|(a, _)| kept(a))
                .map(|(a, c)| (a.clone(), c.clone()))
                .collect(),
            seen: self
                .seen
                .iter()
                .filter(|(a, _)| kept(a))
                .map(|(a, c)| (a.clone(), c.clone()))
                .collect(),
            selected: self.selected.clone().filter(kept),
            apart: self.apart.iter().filter(|a| kept(a)).cloned().collect(),
        }
    }

    /// Whether a bookmark stays connected ("Stay connected").
    pub fn stays(&self, address: &str) -> bool {
        !self.apart.iter().any(|a| a == address)
    }

    pub fn set_stays(&mut self, address: &str, on: bool) {
        self.apart.retain(|a| a != address);
        if !on {
            self.apart.push(address.to_owned());
        }
    }

    fn folder_name(&self, name: &str, except: Option<&str>) -> Result<String, NameError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(NameError::Blank);
        }
        if name.chars().count() > MAX_FOLDER_NAME || name.chars().any(char::is_control) {
            return Err(NameError::TooLong);
        }
        if self
            .folders
            .iter()
            .any(|f| Some(f.id.as_str()) != except && f.name.to_lowercase() == name.to_lowercase())
        {
            return Err(NameError::Taken);
        }
        Ok(name.to_owned())
    }

    /// A name for a new folder: "New folder", or "New folder 2" and so on.
    pub fn new_folder_name(&self) -> String {
        (1..)
            .map(|n| {
                if n == 1 {
                    "New folder".to_owned()
                } else {
                    format!("New folder {n}")
                }
            })
            .find(|name| self.folder_name(name, None).is_ok())
            .unwrap_or_default()
    }

    /// Adds a folder after the others and returns its id.
    pub fn add_folder(&mut self, name: &str) -> Result<String, NameError> {
        let name = self.folder_name(name, None)?;
        if self.folders.len() >= MAX_FOLDERS {
            return Err(NameError::TooLong);
        }
        let id = (1..)
            .map(|n| format!("f{n}"))
            .find(|id| !self.folders.iter().any(|f| &f.id == id))
            .unwrap_or_default();
        self.folders.push(Folder {
            id: id.clone(),
            name,
            collapsed: false,
        });
        Ok(id)
    }

    pub fn rename_folder(&mut self, id: &str, name: &str) -> Result<(), NameError> {
        let name = self.folder_name(name, Some(id))?;
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
            f.name = name;
        }
        Ok(())
    }

    /// Deletes a folder; its bookmarks become loose, first of the loose ones.
    pub fn delete_folder(&mut self, id: &str) {
        self.folders.retain(|f| f.id != id);
        let (out, rest): (Vec<Place>, Vec<Place>) = std::mem::take(&mut self.places)
            .into_iter()
            .partition(|p| p.folder.as_deref() == Some(id));
        let first_loose = rest
            .iter()
            .position(|p| p.folder.is_none())
            .unwrap_or(rest.len());
        self.places = rest;
        let out = out.into_iter().map(|p| Place { folder: None, ..p });
        self.places.splice(first_loose..first_loose, out);
    }

    pub fn set_collapsed(&mut self, id: &str, collapsed: bool) {
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
            f.collapsed = collapsed;
        }
    }

    /// Moves a folder before another one, or to the end.
    pub fn move_folder(&mut self, id: &str, before: Option<&str>) {
        let Some(at) = self.folders.iter().position(|f| f.id == id) else {
            return;
        };
        if before == Some(id) {
            return;
        }
        let folder = self.folders.remove(at);
        let to = before
            .and_then(|b| self.folders.iter().position(|f| f.id == b))
            .unwrap_or(self.folders.len());
        self.folders.insert(to, folder);
    }

    /// Moves a bookmark to `spot`. `addresses` is the list, so a bookmark
    /// not yet placed can be moved too.
    pub fn move_bookmark(&mut self, address: &str, spot: Spot, addresses: &[String]) {
        *self = self.arranged(addresses);
        if matches!(&spot, Spot::Before(b) if b == address) {
            return;
        }
        let Some(at) = self.places.iter().position(|p| p.address == address) else {
            return;
        };
        let mut place = self.places.remove(at);
        let to = match &spot {
            Spot::Before(other) => match self.places.iter().position(|p| &p.address == other) {
                Some(i) => {
                    place.folder = self.places[i].folder.clone();
                    i
                }
                None => return self.places.insert(at, place),
            },
            Spot::End(folder) => {
                let folder = folder
                    .clone()
                    .filter(|id| self.folders.iter().any(|f| &f.id == id));
                place.folder = folder.clone();
                // After the last place in that folder; folders come in their
                // order, so an empty one goes before the next folder's first.
                let rank = |f: &Option<String>| match f {
                    Some(id) => self
                        .folders
                        .iter()
                        .position(|x| &x.id == id)
                        .unwrap_or(usize::MAX),
                    None => usize::MAX,
                };
                let mine = rank(&folder);
                self.places
                    .iter()
                    .position(|p| rank(&p.folder) > mine)
                    .unwrap_or(self.places.len())
            }
        };
        self.places.insert(to, place);
    }

    /// Moves a bookmark one place up or down within its folder (Alt+Up and
    /// Alt+Down). Returns whether it moved.
    pub fn nudge(&mut self, address: &str, up: bool, addresses: &[String]) -> bool {
        *self = self.arranged(addresses);
        let Some(at) = self.places.iter().position(|p| p.address == address) else {
            return false;
        };
        let folder = self.places[at].folder.clone();
        let other = if up {
            self.places[..at].iter().rposition(|p| p.folder == folder)
        } else {
            self.places[at + 1..]
                .iter()
                .position(|p| p.folder == folder)
                .map(|i| at + 1 + i)
        };
        match other {
            Some(other) => {
                self.places.swap(at, other);
                true
            }
            None => false,
        }
    }

    /// The bookmark's address changed: everything kept for it follows.
    pub fn readdress(&mut self, old: &str, new: &str) {
        for p in self.places.iter_mut().filter(|p| p.address == old) {
            p.address = new.to_owned();
        }
        if let Some(c) = self.channels.remove(old) {
            self.channels.insert(new.to_owned(), c);
        }
        if let Some(c) = self.seen.remove(old) {
            self.seen.insert(new.to_owned(), c);
        }
        if self.selected.as_deref() == Some(old) {
            self.selected = Some(new.to_owned());
        }
        for a in self.apart.iter_mut().filter(|a| *a == old) {
            *a = new.to_owned();
        }
    }

    /// Remembers the channels a server has now, for its default-channel picker.
    pub fn saw(&mut self, address: &str, channels: Vec<Channel>) {
        let mut channels = channels;
        channels.truncate(MAX_SEEN);
        self.seen.insert(address.to_owned(), channels);
    }
}

fn load(root: &Path) -> std::io::Result<Layout> {
    let path = root.join(FILE);
    if !exists(&path)? {
        return Ok(Layout::default());
    }
    let mut sealed = read(&path)?;
    let plain = protect(&mut sealed, &mut DOMAIN.to_vec(), false)?;
    serde_json::from_slice(&plain).map_err(|_| std::io::ErrorKind::InvalidData.into())
}

fn save(root: &Path, layout: &Layout) -> std::io::Result<()> {
    let mut plain = serde_json::to_vec(layout)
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

impl NativeProfile {
    /// How bookmarks are arranged here. A missing or unreadable file is an
    /// empty layout: every bookmark loose, in the list's order.
    pub fn bookmark_layout(&self) -> Layout {
        load(&self.root).unwrap_or_default()
    }

    /// Saves the layout, keeping only the bookmarks saved now.
    pub fn save_bookmark_layout(&self, layout: &Layout) -> std::io::Result<()> {
        let addresses = self.bookmark_addresses();
        save(&self.root, &layout.arranged(&addresses))
    }

    /// Every bookmark's address (`host:port`), in the list's order.
    pub fn bookmark_addresses(&self) -> Vec<String> {
        self.servers()
            .bookmarks()
            .iter()
            .map(|b| format!("{}:{}", b.host, b.port))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bookmark_stays_connected_unless_switched_off() {
        // Arranged before there was a switch: everything is on.
        let mut layout: Layout =
            serde_json::from_str(r#"{"places":[{"address":"home:1"}],"selected":"home:1"}"#)
                .unwrap();
        assert!(layout.stays("home:1") && layout.stays("new:1"));
        layout.set_stays("home:1", false);
        layout.set_stays("home:1", false);
        assert_eq!(layout.apart, ["home:1"]);
        let saved = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&saved).unwrap(), layout);
        // It follows the bookmark to another address, and goes with it.
        layout.readdress("home:1", "den:1");
        assert!(layout.stays("home:1") && !layout.stays("den:1"));
        assert_eq!(layout.arranged(&["den:1".into()]).apart, ["den:1"]);
        assert!(layout.arranged(&["work:1".into()]).apart.is_empty());
        layout.set_stays("den:1", true);
        assert!(layout.stays("den:1"));
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| format!("{n}:9987")).collect()
    }

    #[test]
    fn bookmarks_without_a_place_are_loose_at_the_end() {
        let addresses = list(&["a", "b", "c"]);
        let mut layout = Layout::default();
        assert_eq!(layout.tree(&addresses).loose, [0, 1, 2]);
        let events = layout.add_folder("Events").unwrap();
        layout.move_bookmark("c:9987", Spot::End(Some(events.clone())), &addresses);
        let tree = layout.tree(&addresses);
        assert_eq!(tree.folders[0].1, [2]);
        assert_eq!(tree.loose, [0, 1]);
        assert_eq!(tree.order(), [2, 0, 1]);
        // A bookmark removed since is dropped; a new one is loose.
        let now = list(&["b", "c", "d"]);
        let tree = layout.tree(&now);
        assert_eq!(
            (tree.folders[0].1.clone(), tree.loose.clone()),
            (vec![1], vec![0, 2])
        );
        assert!(
            layout
                .arranged(&now)
                .places
                .iter()
                .all(|p| p.address != "a:9987")
        );
    }

    #[test]
    fn folder_names_are_trimmed_unique_and_short() {
        let mut layout = Layout::default();
        assert_eq!(layout.new_folder_name(), "New folder");
        let id = layout.add_folder("  Friends ").unwrap();
        assert_eq!(layout.folders[0].name, "Friends");
        assert_eq!(layout.add_folder("friends"), Err(NameError::Taken));
        assert_eq!(layout.add_folder("   "), Err(NameError::Blank));
        assert_eq!(layout.add_folder(&"x".repeat(65)), Err(NameError::TooLong));
        assert!(layout.add_folder(&"x".repeat(64)).is_ok());
        // Renaming to its own name, in other case, is fine.
        assert_eq!(layout.rename_folder(&id, "FRIENDS"), Ok(()));
        layout.add_folder("New folder").unwrap();
        assert_eq!(layout.new_folder_name(), "New folder 2");
    }

    #[test]
    fn deleting_a_folder_keeps_its_bookmarks() {
        let addresses = list(&["a", "b", "c"]);
        let mut layout = Layout::default();
        let teams = layout.add_folder("Teams").unwrap();
        layout.move_bookmark("b:9987", Spot::End(Some(teams.clone())), &addresses);
        layout.move_bookmark("c:9987", Spot::End(Some(teams.clone())), &addresses);
        layout.delete_folder(&teams);
        let tree = layout.tree(&addresses);
        assert!(tree.folders.is_empty());
        // They lead the loose ones, in the order they had.
        assert_eq!(tree.loose, [1, 2, 0]);
    }

    #[test]
    fn bookmarks_move_between_folders_and_within_them() {
        let addresses = list(&["a", "b", "c", "d"]);
        let mut layout = Layout::default();
        let one = layout.add_folder("One").unwrap();
        let two = layout.add_folder("Two").unwrap();
        for a in ["a", "b"] {
            layout.move_bookmark(
                &format!("{a}:9987"),
                Spot::End(Some(one.clone())),
                &addresses,
            );
        }
        layout.move_bookmark("c:9987", Spot::End(Some(two.clone())), &addresses);
        // Dropped before a, it joins One there.
        layout.move_bookmark("d:9987", Spot::Before("a:9987".into()), &addresses);
        let tree = layout.tree(&addresses);
        assert_eq!(tree.folders[0].1, [3, 0, 1]);
        assert_eq!(tree.folders[1].1, [2]);
        // Alt+Down moves within the folder and stops at its end.
        assert!(layout.nudge("d:9987", false, &addresses));
        assert_eq!(layout.tree(&addresses).folders[0].1, [0, 3, 1]);
        assert!(layout.nudge("b:9987", true, &addresses));
        assert!(!layout.nudge("c:9987", true, &addresses));
        // Out of the folders, to the end of the loose ones.
        layout.move_bookmark("a:9987", Spot::End(None), &addresses);
        let tree = layout.tree(&addresses);
        assert_eq!(
            (tree.folders[0].1.clone(), tree.loose.clone()),
            (vec![1, 3], vec![0])
        );
        // Folders reorder.
        layout.move_folder(&two, Some(&one));
        assert_eq!(layout.tree(&addresses).folders[0].0.name, "Two");
    }

    #[test]
    fn a_new_address_keeps_everything_kept_for_the_bookmark() {
        let addresses = list(&["a", "b"]);
        let mut layout = Layout::default();
        let id = layout.add_folder("F").unwrap();
        layout.move_bookmark("a:9987", Spot::End(Some(id)), &addresses);
        layout.channels.insert(
            "a:9987".into(),
            Channel {
                id: "c1".into(),
                name: "Lobby".into(),
            },
        );
        layout.saw(
            "a:9987",
            vec![Channel {
                id: "c1".into(),
                name: "Lobby".into(),
            }],
        );
        layout.selected = Some("a:9987".into());
        layout.readdress("a:9987", "z:9000");
        let now = vec!["z:9000".to_owned(), "b:9987".to_owned()];
        let arranged = layout.arranged(&now);
        assert_eq!(arranged.tree(&now).folders[0].1, [0]);
        assert_eq!(arranged.channels["z:9000"].name, "Lobby");
        assert_eq!(arranged.seen["z:9000"].len(), 1);
        assert_eq!(arranged.selected.as_deref(), Some("z:9000"));
    }
}
