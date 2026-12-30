//! Host-only access records. Invitations admit new devices. Once admitted,
//! a device keeps the role assigned here, even if its original link expires.
use super::{
    Result, Store, random_key,
    store::{digest, read, safe},
};
use figcraft_collab_net::offline::Role;
use serde::{Deserialize, Serialize};

const FILE: &str = "grants.json";
const LIMIT: usize = 64;
const INVALID: &str = "Invalid team access records.";
const ROLES: [(Role, &str); 3] = [(Role::Editor, "editor"), (Role::Commenter, "commenter"), (Role::Viewer, "viewer")];

fn parse(key: &str) -> Option<Role> {
    ROLES.iter().find_map(|&(role, label)| (key == label).then_some(role))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && name.trim() == name && !name.chars().any(char::is_control)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    id: String,
    name: String,
    role: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Records {
    owner: String,
    tickets: [String; 3],
    members: Vec<Member>,
}

impl Records {
    fn valid(&self, owner: &str) -> bool {
        self.owner == owner
            && self.members.len() <= LIMIT
            && (self.tickets.iter().all(String::is_empty)
                || self.tickets.iter().enumerate().all(|(i, t)| digest(t) && !self.tickets[..i].contains(t)))
            && self.members.iter().enumerate().all(|(i, m)| {
                digest(&m.id)
                    && m.id != owner
                    && valid_name(&m.name)
                    && parse(&m.role).is_some()
                    && !self.members[..i].iter().any(|other| other.id == m.id)
            })
    }
}

pub(super) struct Grants {
    store: Store,
    records: Records,
}

impl Grants {
    pub fn open(store: &Store, owner: String) -> Result<Self> {
        if !digest(&owner) {
            return Err(INVALID.into());
        }
        let path = safe(&store.0, FILE)?;
        let records = match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                let records: Records = serde_json::from_slice(&read(&path, 64 * 1024)?).map_err(|_| INVALID)?;
                if !records.valid(&owner) {
                    return Err(INVALID.into());
                }
                records
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // A missing file is a legacy team only on the first open.
                let marker = safe(&store.0, "grants.initialized")?;
                std::fs::File::create_new(marker).map_err(|_| INVALID)?;
                let initial = Records { owner, tickets: Default::default(), members: Vec::new() };
                store.save(FILE, &initial)?;
                initial
            }
            _ => return Err(INVALID.into()),
        };
        Ok(Self { store: store.clone(), records })
    }

    fn commit(&mut self, next: Records) -> Result<()> {
        if !next.valid(&self.records.owner) {
            return Err(INVALID.into());
        }
        self.store.save(FILE, &next)?;
        self.records = next;
        Ok(())
    }

    pub fn authorize(&mut self, id: &str, invite: Role, ticket: &str, name: Option<&str>) -> Result<Role> {
        // The caller derives the ID from the authenticated device secret.
        if id == self.records.owner {
            return Ok(Role::Editor);
        }
        if !digest(id) {
            return Err("Invalid team member.".into());
        }
        let name = name.map(str::trim);
        if name.is_some_and(|n| !valid_name(n)) {
            return Err("Invalid team member name.".into());
        }
        if let Some((index, member)) = self.records.members.iter().enumerate().find(|(_, m)| m.id == id) {
            let role = parse(&member.role).ok_or(INVALID)?;
            if let Some(new_name) = name.filter(|n| *n != member.name) {
                let mut next = self.records.clone();
                next.members[index].name = new_name.to_owned();
                self.commit(next)?;
            }
            return Ok(role);
        }
        if self.ticket(invite) != ticket {
            return Err(super::REINVITE.into());
        }
        if self.records.members.len() >= LIMIT {
            return Err("This team has reached its member limit.".into());
        }
        let mut next = self.records.clone();
        let role = ROLES.iter().find(|(r, _)| *r == invite).ok_or(INVALID)?.1;
        next.members.push(Member { id: id.to_owned(), name: name.unwrap_or("Guest").to_owned(), role: role.to_owned() });
        self.commit(next)?;
        Ok(invite)
    }

    pub fn change(&mut self, id: &str, role: &str) -> Result<()> {
        parse(role).ok_or("Invalid team role.")?;
        let mut next = self.records.clone();
        let member = next.members.iter_mut().find(|m| m.id == id).ok_or("Unknown team member.")?;
        if member.role == role {
            return Ok(());
        }
        member.role = role.to_owned();
        self.commit_with_new_tickets(next)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        // The owner is never in the member list.
        let index = self.records.members.iter().position(|m| m.id == id).ok_or("Unknown team member.")?;
        let mut next = self.records.clone();
        next.members.remove(index);
        self.commit_with_new_tickets(next)
    }

    fn commit_with_new_tickets(&mut self, mut next: Records) -> Result<()> {
        // A removed or downgraded member could reuse any old invitation with a fresh device ID.
        next.tickets = [random_key()?, random_key()?, random_key()?];
        self.commit(next)
    }

    pub fn members(&self) -> Vec<(String, String, String)> {
        self.records.members.iter().map(|m| (m.id.clone(), m.name.clone(), m.role.clone())).collect()
    }

    pub fn ticket(&self, role: Role) -> &str {
        &self.records.tickets[match role {
            Role::Editor => 0,
            Role::Commenter => 1,
            Role::Viewer => 2,
        }]
    }

    pub fn role(&self, id: &str) -> Option<Role> {
        if id == self.records.owner {
            return Some(Role::Editor);
        }
        parse(&self.records.members.iter().find(|m| m.id == id)?.role)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Role::{Commenter, Editor, Viewer};

    #[test]
    fn host_changes_survive_restarts_and_close_old_invitations() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_owned()).unwrap();
        let owner = "a".repeat(64);
        let member = "b".repeat(64);
        let fresh = "c".repeat(64);
        let mut grants = Grants::open(&store, owner.clone()).unwrap();
        assert_eq!(grants.authorize(&owner, Viewer, "", None).unwrap(), Editor);
        assert!(grants.change(&owner, "viewer").is_err());
        assert!(grants.members().is_empty());
        grants.authorize(&member, Editor, "", None).unwrap();
        grants.change(&member, "viewer").unwrap();
        let mut grants = Grants::open(&store, owner.clone()).unwrap();
        assert_eq!(grants.authorize(&member, Editor, "", Some("Bee")).unwrap(), Viewer);
        assert!(Grants::open(&store, member.clone()).is_err());
        for (role, _) in ROLES {
            assert!(grants.authorize(&fresh, role, "", None).is_err());
        }
        let ticket = grants.ticket(Commenter).to_owned();
        assert!(grants.authorize(&fresh, Editor, &ticket, None).is_err());
        grants.change(&member, "commenter").unwrap();
        assert!(grants.authorize(&fresh, Commenter, &ticket, None).is_err());
        let current = grants.ticket(Commenter).to_owned();
        assert_eq!(grants.authorize(&fresh, Commenter, &current, None).unwrap(), Commenter);
        assert_eq!(Grants::open(&store, owner).unwrap().members()[0].1, "Bee");
    }

    #[test]
    fn removal_survives_restart_and_requires_a_new_invitation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_owned()).unwrap();
        let owner = "a".repeat(64);
        let member = "b".repeat(64);
        let remaining = "c".repeat(64);
        let fresh = "d".repeat(64);
        let mut grants = Grants::open(&store, owner.clone()).unwrap();
        grants.authorize(&member, Editor, "", None).unwrap();
        grants.authorize(&remaining, Editor, "", Some("Bee")).unwrap();
        grants.change(&remaining, "commenter").unwrap();
        let old = ROLES.map(|(role, _)| (role, grants.ticket(role).to_owned()));
        assert!(grants.remove(&owner).is_err());
        assert!(grants.remove(&fresh).is_err());
        assert_eq!(grants.records.tickets, old.clone().map(|(_, ticket)| ticket));
        grants.remove(&member).unwrap();

        let mut grants = Grants::open(&store, owner).unwrap();
        assert_eq!(grants.role(&member), None);
        assert_eq!(grants.members(), vec![(remaining.clone(), "Bee".into(), "commenter".into())]);
        assert_eq!(grants.authorize(&remaining, Editor, "", None).unwrap(), Commenter);
        assert_eq!(grants.authorize(&member, Editor, "", None).unwrap_err(), "Ask the host for a new invitation.");
        for (role, ticket) in old {
            assert!(grants.authorize(&member, role, &ticket, None).is_err());
            assert!(grants.authorize(&fresh, role, &ticket, None).is_err());
        }
        let ticket = grants.ticket(Viewer).to_owned();
        assert!(grants.remove(&member).is_err());
        assert_eq!(grants.authorize(&member, Viewer, &ticket, None).unwrap(), Viewer);
    }

    #[test]
    fn failed_writes_preserve_access_and_missing_or_invalid_records_block_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_owned()).unwrap();
        let owner = "d".repeat(64);
        let member = "e".repeat(64);
        let mut grants = Grants::open(&store, owner.clone()).unwrap();
        grants.authorize(&member, Viewer, "", None).unwrap();
        let path = store.0.join(FILE);
        std::fs::remove_file(&path).unwrap();
        assert!(Grants::open(&store, owner.clone()).is_err());
        std::fs::create_dir(&path).unwrap();
        assert!(grants.change(&member, "editor").is_err());
        assert!(grants.remove(&member).is_err());
        assert_eq!(grants.role(&member), Some(Viewer));
        assert!(grants.ticket(Editor).is_empty());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(path, b"{}").unwrap();
        assert!(Grants::open(&store, owner).is_err());
    }
}
