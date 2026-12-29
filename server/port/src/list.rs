//! The accounts and clients of the server, in `clients.json` (section 5 of the
//! design, K2, K3).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vmlab_link::accounts::{ClientNumber, LastConnection};
use vmlab_link::key::PublicKey;

use crate::limits;

const FILE: &str = "clients.json";

/// The form of the file.
const VERSION: u32 = 1;

/// More than any list has: a client takes about 200 bytes.
const FILE_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("cannot use {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(
        "{} must belong to the account of the port service, and no other account may open it",
        .0.display()
    )]
    NotSafe(PathBuf),
    #[error("{} is not a list of clients: {why}", path.display())]
    Broken { path: PathBuf, why: String },
}

/// An account that may use server mode (U2). Uid and name belong together (U3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub uid: u32,
    pub name: String,
}

/// A paired client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub number: ClientNumber,
    pub name: String,
    /// The uid of its account.
    pub account: u32,
    pub key: PublicKey,
}

/// What the list tells about a client to its user. Nothing is decided by it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Times {
    /// When it was paired, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastConnection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    version: u32,
    pub accounts: Vec<Account>,
    pub clients: Vec<Client>,
    #[serde(default)]
    pub times: BTreeMap<ClientNumber, Times>,
}

/// Why a text of a user names no client.
#[derive(Debug, PartialEq, Eq)]
pub enum NoClient {
    Unknown,
    /// More than one has this name.
    Many(Vec<ClientNumber>),
}

impl Default for List {
    fn default() -> Self {
        Self {
            version: VERSION,
            accounts: Vec::new(),
            clients: Vec::new(),
            times: BTreeMap::new(),
        }
    }
}

impl List {
    pub fn new(accounts: Vec<Account>, clients: Vec<Client>) -> Self {
        Self {
            accounts,
            clients,
            ..Self::default()
        }
    }

    pub fn account(&self, uid: u32) -> Option<&Account> {
        self.accounts.iter().find(|account| account.uid == uid)
    }

    pub fn by_key(&self, key: PublicKey) -> Option<&Client> {
        self.clients.iter().find(|client| client.key == key)
    }

    pub fn client(&self, number: ClientNumber) -> Option<&Client> {
        self.clients.iter().find(|client| client.number == number)
    }

    /// The clients of one account, or all of them.
    pub fn clients_of(&self, account: Option<u32>) -> impl Iterator<Item = &Client> {
        let of = move |client: &&Client| account.is_none_or(|uid| client.account == uid);
        self.clients.iter().filter(of)
    }

    /// The client that a user names by its number or its name. A client of
    /// another account is as unknown as one that is not there.
    pub fn find(&self, text: &str, account: Option<u32>) -> Result<&Client, NoClient> {
        if let Ok(number) = text.parse()
            && let Some(client) = self.clients_of(account).find(|c| c.number == number)
        {
            return Ok(client);
        }
        let named: Vec<_> = self
            .clients_of(account)
            .filter(|client| client.name == text)
            .collect();
        match named[..] {
            [] => Err(NoClient::Unknown),
            [client] => Ok(client),
            _ => Err(NoClient::Many(named.iter().map(|c| c.number).collect())),
        }
    }

    pub fn remove(&mut self, number: ClientNumber) {
        self.clients.retain(|client| client.number != number);
        self.forget_times();
    }

    /// Takes an account out, with its clients (K9).
    pub fn disallow(&mut self, uid: u32) {
        self.accounts.retain(|account| account.uid != uid);
        self.clients.retain(|client| client.account != uid);
        self.forget_times();
    }

    fn forget_times(&mut self) {
        let clients = &self.clients;
        self.times
            .retain(|number, _| clients.iter().any(|client| client.number == *number));
    }

    /// Takes the last connections from the list that this one replaces, which
    /// may have changed while this one was written.
    pub fn keep_last_of(&mut self, old: &List) {
        for (number, times) in &old.times {
            if self.client(*number).is_some() && times.last.is_some() {
                self.times.entry(*number).or_default().last = times.last;
            }
        }
    }

    /// Allows an account. When its uid or its name was allowed before with
    /// another partner, that was another account: it goes, with its clients
    /// (U3). `false` when the account is in the list already.
    pub fn allow(&mut self, new: Account) -> bool {
        if self.accounts.contains(&new) {
            return false;
        }
        let gone: Vec<u32> = self
            .accounts
            .extract_if(.., |old| old.uid == new.uid || old.name == new.name)
            .map(|old| old.uid)
            .collect();
        self.clients
            .retain(|client| !gone.contains(&client.account));
        self.forget_times();
        self.accounts.push(new);
        true
    }

    fn check(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!("version {} is not known here", self.version));
        }
        for (i, account) in self.accounts.iter().enumerate() {
            if account.uid == 0 {
                return Err("root cannot be in it".into());
            }
            let twice = |a: &Account| a.uid == account.uid || a.name == account.name;
            if self.accounts[..i].iter().any(twice) {
                return Err(format!("the account {} is in it twice", account.uid));
            }
            let clients = self.clients.iter().filter(|c| c.account == account.uid);
            if clients.count() > limits::CLIENTS {
                return Err(format!("the account {} has too many clients", account.uid));
            }
        }
        for (i, client) in self.clients.iter().enumerate() {
            let twice = |c: &Client| c.number == client.number || c.key == client.key;
            if self.clients[..i].iter().any(twice) {
                return Err(format!("the client {} is in it twice", client.number));
            }
            if self.account(client.account).is_none() {
                return Err(format!("the client {} has no account", client.number));
            }
        }
        Ok(())
    }

    /// Reads the list. There is none before the first account is allowed. One
    /// that cannot be read is an error and never an empty list.
    pub fn load(folder: &Path) -> Result<Self, ListError> {
        let path = folder.join(FILE);
        let error = |source| ListError::Io {
            path: path.clone(),
            source,
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits())
            .open(&path);
        let file = match file {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            file => file.map_err(error)?,
        };
        let meta = file.metadata().map_err(error)?;
        if !meta.is_file() || !only_ours(&meta) {
            return Err(ListError::NotSafe(path));
        }
        let mut text = Vec::new();
        file.take(FILE_LIMIT)
            .read_to_end(&mut text)
            .map_err(error)?;
        let broken = |why| ListError::Broken {
            path: path.clone(),
            why,
        };
        let list: Self = serde_json::from_slice(&text).map_err(|e| broken(e.to_string()))?;
        list.check().map_err(broken)?;
        Ok(list)
    }

    /// Writes the list so that the old or the new one is on disk at any time,
    /// and the new one when this returns.
    pub fn save(&self, folder: &Path) -> Result<(), ListError> {
        let path = folder.join(FILE);
        let write = || {
            // Made with mode 0600.
            let mut file = tempfile::NamedTempFile::new_in(folder)?;
            serde_json::to_writer_pretty(&mut file, self)?;
            file.write_all(b"\n")?;
            file.as_file().sync_all()?;
            file.persist(&path).map_err(|e| e.error)?;
            File::open(folder)?.sync_all()
        };
        write().map_err(|source| ListError::Io {
            path: path.clone(),
            source,
        })
    }
}

fn only_ours(meta: &std::fs::Metadata) -> bool {
    meta.uid() == nix::unistd::geteuid().as_raw() && meta.mode() & 0o077 == 0
}

/// Refuses a folder for key and list that another account can open.
pub fn check_folder(folder: &Path) -> Result<(), ListError> {
    let meta = std::fs::symlink_metadata(folder).map_err(|source| ListError::Io {
        path: folder.to_owned(),
        source,
    })?;
    if !meta.is_dir() || !only_ours(&meta) {
        return Err(ListError::NotSafe(folder.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn account(uid: u32, name: &str) -> Account {
        Account {
            uid,
            name: name.into(),
        }
    }

    fn client(n: u8, account: u32) -> Client {
        let mut der = [n; 44];
        der[..12].copy_from_slice(&[
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
        ]);
        Client {
            number: ClientNumber([n; 16]),
            name: format!("client {n}"),
            account,
            key: PublicKey::from_der(&der).unwrap(),
        }
    }

    fn list() -> List {
        List {
            accounts: vec![account(1000, "alice"), account(1001, "bob")],
            clients: vec![client(1, 1000), client(2, 1001), client(3, 1000)],
            ..List::default()
        }
    }

    #[test]
    fn a_list_is_read_as_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(List::load(dir.path()).unwrap(), List::default());
        list().save(dir.path()).unwrap();
        assert_eq!(List::load(dir.path()).unwrap(), list());
        let path = dir.path().join(FILE);
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o7777, 0o600);
        // No temporary file stays.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_client_is_found_by_its_number_or_its_name_in_its_account() {
        let mut list = list();
        let (alice, bob) = (Some(1000), Some(1001));
        let found = |list: &List, text: &str, account| list.find(text, account).map(|c| c.number);
        let one = ClientNumber([1; 16]);
        assert_eq!(found(&list, "client 1", alice), Ok(one));
        assert_eq!(found(&list, &one.to_string(), alice), Ok(one));
        // For bob it is not there. The administrator sees all.
        assert_eq!(found(&list, "client 1", bob), Err(NoClient::Unknown));
        let number = found(&list, &one.to_string(), bob);
        assert_eq!(number, Err(NoClient::Unknown));
        assert_eq!(found(&list, "client 1", None), Ok(one));

        list.clients[2].name = "client 1".into();
        let three = ClientNumber([3; 16]);
        let many = NoClient::Many(vec![one, three]);
        assert_eq!(found(&list, "client 1", alice), Err(many));
        // The name of one that is the number of another one changes nothing.
        list.clients[2].name = one.to_string();
        assert_eq!(found(&list, &one.to_string(), alice), Ok(one));
    }

    #[test]
    fn what_is_gone_leaves_no_times() {
        let times = |paired| Times {
            paired: Some(paired),
            last: None,
        };
        let mut list = list();
        for n in 1..=3 {
            list.times.insert(ClientNumber([n; 16]), times(n.into()));
        }
        let mut old = list.clone();
        list.remove(ClientNumber([1; 16]));
        assert_eq!((list.clients.len(), list.times.len()), (2, 2));
        // A connection came while the new list was written.
        let last = LastConnection {
            time: 9,
            address: "192.0.2.1".parse().unwrap(),
        };
        for times in old.times.values_mut() {
            times.last = Some(last);
        }
        list.keep_last_of(&old);
        assert_eq!(list.times.len(), 2);
        let kept = &list.times[&ClientNumber([2; 16])];
        assert_eq!((kept.paired, kept.last), (Some(2), Some(last)));
        list.disallow(1001);
        assert_eq!(list.accounts, [account(1000, "alice")]);
        assert_eq!(list.clients, [client(3, 1000)]);
        assert_eq!(list.times.len(), 1);

        let dir = tempfile::tempdir().unwrap();
        list.save(dir.path()).unwrap();
        assert_eq!(List::load(dir.path()).unwrap(), list);
    }

    #[test]
    fn a_list_that_cannot_be_trusted_is_no_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let put = |text: &str| {
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        let changed = |change: fn(&mut List)| {
            let mut list = list();
            change(&mut list);
            serde_json::to_string(&list).unwrap()
        };
        let broken = [
            String::new(),
            "{}".into(),
            changed(|l| l.version = 2),
            changed(|l| l.accounts[0].uid = 0),
            changed(|l| l.accounts[1].uid = 1000),
            changed(|l| l.accounts[1].name = "alice".into()),
            changed(|l| l.clients[1].key = l.clients[0].key),
            changed(|l| l.clients[1].number = l.clients[0].number),
            changed(|l| l.clients[1].account = 1002),
            changed(|l| l.clients = (0..33).map(|n| client(n, 1000)).collect()),
        ];
        for text in broken {
            put(&text);
            let error = List::load(dir.path()).unwrap_err();
            assert!(matches!(error, ListError::Broken { .. }), "{text}: {error}");
        }

        list().save(dir.path()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(List::load(dir.path()), Err(ListError::NotSafe(_))));
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        assert!(List::load(dir.path()).is_err());
    }

    #[test]
    fn the_folder_belongs_to_the_service_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mode = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(dir.path(), mode).unwrap();
            check_folder(dir.path())
        };
        assert!(mode(0o700).is_ok());
        assert!(mode(0o755).is_err());
        assert!(mode(0o770).is_err());
    }

    #[test]
    fn an_account_with_the_uid_or_the_name_of_an_old_one_starts_empty() {
        let mut same = list();
        assert!(!same.allow(account(1000, "alice")));
        assert_eq!(same, list());

        // The uid went to somebody else.
        let mut uid = list();
        assert!(uid.allow(account(1000, "carol")));
        assert_eq!(uid.accounts, [account(1001, "bob"), account(1000, "carol")]);
        assert_eq!(uid.clients, [client(2, 1001)]);

        // The account was made again with another uid.
        let mut name = list();
        assert!(name.allow(account(1005, "alice")));
        assert_eq!(name.clients, [client(2, 1001)]);

        let mut more = list();
        assert!(more.allow(account(1005, "carol")));
        assert_eq!(more.clients, list().clients);
        assert_eq!(more.accounts.len(), 3);
    }
}
