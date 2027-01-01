//! A team's acknowledged base is private to this device. Resolving an edit
//! requires the exact local and remote versions that were shown to the user.
use super::store::{DOCUMENT, ENTRY, Index, MANIFEST, MIRROR, Scan, Store, directory, mirror, read, safe, write};
use super::wire::{Head, Remote};
use super::{Result, err, text};
use figcraft_doc::Document;
use figcraft_engine::offline_merge::{self, Conflict};
use figcraft_format::image_hash;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

fn editor() -> String {
    "editor".into()
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct State {
    pub invite: String,
    pub host: bool,
    #[serde(default)]
    pub auto_host: bool,
    // Existing Goal 24 invites were all editor invites.
    #[serde(default = "editor")]
    pub role: String,
    #[serde(default)]
    pub title: String,
    pub paused: bool,
    // Until the first authorized snapshot is durable, keep any edits
    // from the previous membership out of automatic reconciliation.
    #[serde(default)]
    pub rejoining: bool,
    pub base: Head,
    pub history: Vec<(String, String)>,
}

#[derive(Clone)]
pub(super) struct Project {
    pub root: PathBuf,
    pub store: Store,
    pub state: State,
}
#[derive(Default, Clone)]
pub(super) struct Review {
    pub revision: u64,
    pub local: String,
    pub choices: BTreeMap<String, String>,
    pub conflicts: Vec<Conflict>,
}
pub(super) struct Round {
    pub role: String,
    pub restricted: bool,
    pub before: Scan,
    pub head: Head,
    pub doc: Option<Arc<Document>>,
    pub review: Review,
    pub transferred: usize,
    pub restoring: bool,
    // When a merge changes both sides, install the merged copy locally first.
    // Its next upload is based on the remote head, not the uninstalled merge.
    pub publish_from: Option<Head>,
}

fn bytes(store: &Store, key: Option<&String>) -> Result<Vec<u8>> {
    key.map(|k| store.get(k)).unwrap_or_else(|| Ok(vec![]))
}

fn reconcile(store: &Store, base: &Index, mine: &Index, team: &Index, doc: &Document, review: &mut Review) -> Result<Index> {
    if mine == base || mine == team {
        return Ok(team.clone());
    }
    if team == base {
        return Ok(mine.clone());
    }
    let mut out = team.clone();
    if mine[DOCUMENT] != base[DOCUMENT] && mine[DOCUMENT] != team[DOCUMENT] {
        if team[DOCUMENT] == base[DOCUMENT] {
            out.retain(|k, _| !k.starts_with('@'));
            out.extend(mine.iter().filter(|(k, _)| k.starts_with('@')).map(|(k, v)| (k.clone(), v.clone())));
        } else {
            let ancestor = store.document(base)?;
            let latest = store.document(team)?;
            let (merged, conflicts) = offline_merge::merge(&ancestor, doc, &latest, &review.choices)?;
            review.conflicts.extend(conflicts);
            store.capture_doc(&merged, &mut out)?;
        }
    }
    let names: BTreeSet<_> = base.keys().chain(mine.keys()).chain(team.keys()).filter(|k| !k.starts_with('@')).collect();
    for path in names {
        let (b, m, t) = (base.get(path), mine.get(path), team.get(path));
        if m == t || m == b {
            continue;
        }
        if t != b {
            let (prior, left, right) = (bytes(store, b)?, bytes(store, m)?, bytes(store, t)?);
            if m.is_some()
                && t.is_some()
                && (b.is_some() || path == ".figcraft-design-boards.json")
                && !path.starts_with(".figcraft-ready/")
                && !path.starts_with("_runtime/")
                && (path.ends_with(".tsx") || path.ends_with(".jsx") || path.ends_with(".css") || path.ends_with(".html") || path.ends_with(".json"))
                && let Some(data) = text::merge(path, &prior, &left, &right)
            {
                out.insert(path.clone(), store.put(&data)?);
                continue;
            }
            let key = format!("source/{path}");
            match review.choices.get(&key).map(String::as_str) {
                Some("mine") => {}
                Some("team" | "both") => continue,
                _ => {
                    review.conflicts.push(Conflict {
                        key,
                        label: path.clone(),
                        mine: if m.is_none() { "Deleted".into() } else { text::preview(&prior, &left) },
                        team: if t.is_none() { "Deleted".into() } else { text::preview(&prior, &right) },
                    });
                    continue;
                }
            }
        }
        if let Some(key) = m {
            out.insert(path.clone(), key.clone());
        } else {
            out.remove(path);
        }
    }
    Ok(out)
}

impl Project {
    pub fn remember(&self) -> Result<()> {
        self.store.save("state.json", &self.state)
    }
    pub fn checkpoint(&mut self, files: &Index, reason: &str) -> Result<()> {
        let now = chrono::Local::now();
        let key = image_hash(&serde_json::to_vec(files).map_err(err)?);
        if self.state.history.last().is_some_and(|(id, _)| id == &key) {
            return Ok(());
        }
        self.store.save(&format!("{key}.json"), files)?;
        self.state.history.push((key, format!("{} · {reason}", now.format("%Y-%m-%d %H:%M:%S"))));
        self.remember()
    }
    // Only a saved local snapshot may be published. If the reply was lost or
    // local edits overtook it, reconcile against the exact accepted snapshot
    // rather than treating the client's own additions as foreign ID collisions.
    fn recover_base(&self, remote: &mut Remote<'_>, latest: &Head) -> Result<Head> {
        let mut base = self.state.base.clone();
        for file in ["confirmed.json", "pending.json"] {
            if !safe(&self.store.0, file)?.try_exists().map_err(err)? {
                continue;
            }
            let saved: Head = self.store.load(file)?;
            if saved.revision <= base.revision {
                continue;
            }
            if file == "pending.json" && !remote.accepted(&saved, latest)? {
                continue;
            }
            if saved.revision > latest.revision {
                return Err("The host is on an older revision. Local changes were kept.".into());
            }
            self.store.check(&saved.files)?;
            base = saved;
        }
        Ok(base)
    }

    pub fn sync(&self, doc: &Document, scan: Scan, mut review: Review, restore: Option<String>, cancel: &super::net::Cancellation) -> Result<Round> {
        let base = &self.state.base;
        if let Some(id) = restore {
            if !self.state.history.iter().any(|(key, _)| *key == id) {
                return Err("Unknown saved version.".into());
            }
            let mut files: Index = self.store.load(&format!("{id}.json"))?;
            // Restoring design history must not roll production back.
            files.retain(|name, _| !name.starts_with(MIRROR));
            files.extend(mirror(&scan.files).map(|(k, v)| (k.clone(), v.clone())));
            // Approvals are append-only, including when an old version returns.
            files.extend(scan.files.iter().filter(|(p, _)| p.starts_with(".figcraft-ready/")).map(|(p, h)| (p.clone(), h.clone())));
            let restored = self.store.document(&files)?;
            return Ok(Round {
                role: self.state.role.clone(),
                restricted: false,
                before: scan,
                head: Head { revision: base.revision, files },
                doc: Some(restored),
                review: Review::default(),
                transferred: 0,
                restoring: true,
                publish_from: None,
            });
        }
        let mut remote = Remote { cancel: cancel.clone(), store: &self.store, invite: &self.state.invite, transferred: 0 };
        let (team, role) = remote.fetch(base)?;
        let base = self.recover_base(&mut remote, &team)?;
        // Treat a guest mirror as a cache, even if a local tool edited it.
        // Keep the real scan for installation's concurrent edit check.
        let mut mine = scan.files.clone();
        if !self.state.host {
            mine.retain(|name, _| !name.starts_with(MIRROR));
            mine.extend(mirror(&base.files).map(|(k, v)| (k.clone(), v.clone())));
        }
        // Don't publish an old offline edit under newly restricted access.
        // finish() checkpoints it before applying the authorized team version.
        if (self.state.rejoining || role != "editor") && mine != base.files && mine != team.files {
            let allowed = if !self.state.rejoining && role == "commenter" {
                let mut expected = (*self.store.document(&base.files)?).clone();
                expected.comments.clone_from(&doc.comments);
                let mut check = base.files.clone();
                self.store.capture_doc(&expected, &mut check)?;
                check == mine
            } else {
                false
            };
            if !allowed {
                let doc = Some(self.store.document(&team.files)?);
                return Ok(Round {
                    role,
                    restricted: true,
                    before: scan,
                    head: team,
                    doc,
                    review: Review::default(),
                    transferred: remote.transferred,
                    restoring: false,
                    publish_from: None,
                });
            }
        }
        let local = image_hash(&serde_json::to_vec(&scan.files).map_err(err)?);
        if review.revision != team.revision || review.local != local {
            review = Review { revision: team.revision, local, ..Review::default() };
        }
        review.conflicts.clear();
        let files = reconcile(&self.store, &base.files, &mine, &team.files, doc, &mut review)?;
        if !review.conflicts.is_empty() {
            return Ok(Round {
                role,
                restricted: false,
                before: scan,
                head: team,
                doc: None,
                review,
                transferred: remote.transferred,
                restoring: false,
                publish_from: None,
            });
        }
        if files.get(".figcraft-code-preview-id") != base.files.get(".figcraft-code-preview-id")
            || base.files.iter().any(|(name, key)| name.starts_with(".figcraft-ready/") && files.get(name) != Some(key))
        {
            return Err("Reconnect the original design and restore its approved files before syncing.".into());
        }
        let updated = if files[DOCUMENT] != scan.files[DOCUMENT] { Some(self.store.document(&files)?) } else { None };
        let mut publish_from = None;
        let head = if files == team.files {
            team
        } else if files != scan.files {
            // No network writes until the UI has checked the snapshot, installed
            // the source files and durably saved the reconciled native document.
            let revision = team.revision;
            publish_from = Some(team);
            Head { revision, files }
        } else {
            if cancel.cancelled() {
                return Err("Sync cancelled.".into());
            }
            if base.revision > self.state.base.revision {
                self.store.save("confirmed.json", &base)?;
            }
            let target = Head { revision: team.revision.checked_add(1).ok_or("Team history full.")?, files };
            self.store.save("pending.json", &target)?;
            let accepted = remote.push(team, target.files)?;
            self.store.save("confirmed.json", &accepted)?;
            accepted
        };
        Ok(Round {
            role,
            restricted: false,
            before: scan,
            head,
            doc: updated,
            review: Review::default(),
            transferred: remote.transferred,
            restoring: false,
            publish_from,
        })
    }

    // Validate all affected files again before touching any. A failed install
    // rolls back only what we wrote, preserving concurrent external edits.
    pub fn install(&self, from: &Index, to: &Index) -> Result<()> {
        self.store.check(to)?;
        directory(&self.root)?;
        let changed: BTreeSet<_> = from.keys().chain(to.keys()).filter(|k| !k.starts_with('@') && from.get(*k) != to.get(*k)).collect();
        let mut writes = vec![];
        for name in changed {
            let path = safe(&self.root, name)?;
            let current = if path.try_exists().map_err(err)? { Some(image_hash(&read(&path, 16 << 20)?)) } else { None };
            // A previous interrupted install may have already staged this PNG.
            if name.starts_with(MIRROR) && name != MANIFEST && current.as_ref() == to.get(name) {
                continue;
            }
            if current.as_ref() != from.get(name) {
                return Err("Retry: local source changed during sync.".into());
            }
            if name.starts_with(".figcraft-ready/") && current.is_some() {
                return Err("Approved files cannot be changed.".into());
            }
            let new = to.get(name).map(|id| self.store.get(id)).transpose()?;
            if new.as_ref().is_some_and(|data| data.len() > 16 << 20) {
                return Err("Team source exceeds the per-file limit.".into());
            }
            writes.push((path, current, new));
        }
        // Make all new PNGs available before switching the manifest, and
        // only then retire the old images. Rollback uses the reverse order.
        let manifest = self.root.join(MANIFEST);
        writes.sort_by_key(|(path, _, next)| {
            if path == &manifest {
                1
            } else if next.is_none() {
                2
            } else {
                0
            }
        });
        for (i, (path, _, next)) in writes.iter().enumerate() {
            if let Err(error) = replace(path, next.as_deref()) {
                for (file, key, prior) in writes[..i].iter().rev() {
                    let actual = read(file, 16 << 20).ok();
                    if actual == *prior
                        && let Ok(data) = key.as_ref().map(|h| self.store.get(h)).transpose()
                    {
                        let _ = replace(file, data.as_deref());
                    }
                }
                return Err(error);
            }
        }
        Ok(())
    }
    pub fn missing_cover(&self) -> Result<bool> {
        let file = fs::File::open(safe(&self.root, ENTRY)?).map_err(err)?;
        Ok(figcraft_format::thumbnail::thumbnail_png(file).is_none())
    }

    pub fn materialize(&self) -> Result<PathBuf> {
        let entry = safe(&self.root, ENTRY)?;
        if entry.try_exists().map_err(err)? {
            return Err("This local team copy already exists. Open it from Recent files.".into());
        }
        // Generate the same local cover as a native save, off the UI thread.
        // The shared document stays independent of each machine's renderer.
        let doc = self.store.document(&self.state.base.files)?;
        let cover = figcraft_engine::cmd::file::thumbnail(&doc);
        let archive = figcraft_format::save_bytes(&doc, cover.as_deref()).map_err(err)?;
        self.install(&Index::new(), &self.state.base.files)?;
        write(&entry, &archive)?;
        self.remember()?;
        Ok(entry)
    }
}

fn replace(path: &Path, next: Option<&[u8]>) -> Result<()> {
    if let Some(bytes) = next {
        directory(path.parent().ok_or("No design directory.")?)?;
        write(path, bytes)
    } else {
        fs::remove_file(path).map_err(err)
    }
}
