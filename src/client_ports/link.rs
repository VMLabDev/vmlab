//! The end at the link daemon: it passes the lists of the lab daemons to the
//! client and the answers back, and connects a channel to the socket of its
//! forward. It opens no port, and no path but those sockets (P2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use tokio::io::{copy_bidirectional_with_sizes, split};
use tokio::net::UnixStream;
use tokio::sync::watch;
use tokio::time::sleep;
use tracing::debug;
use vmlab_link::conn::{Channel, Incoming, read_message, send_message};
use vmlab_link::mux::RefuseCode;

use super::{LabPorts, Opened, PIECE, Task, Wanted, from_address};

/// How often it looks for labs that have started.
const LOOK: Duration = Duration::from_millis(500);

/// The labs of the client that have a daemon, with their folders there.
pub(crate) type Labs = BTreeMap<String, PathBuf>;

/// Serves one channel of the kind `ports` until it ends.
pub(crate) async fn serve(
    channel: Channel,
    runtime: &Path,
    labs: impl Fn() -> Result<Labs>,
) -> Result<()> {
    let (mut from_client, mut to_client) = split(channel);
    let present = Arc::new(watch::Sender::new(BTreeMap::new()));
    let opened = watch::Sender::new(Vec::new());
    let find = async {
        let mut watched: BTreeMap<String, (PathBuf, Task)> = BTreeMap::new();
        loop {
            match labs() {
                Ok(labs) => {
                    watched.retain(|name, (folder, task)| {
                        labs.get(name) == Some(folder) && !task.0.is_finished()
                    });
                    // A lab without a daemon has no forwards.
                    present.send_if_modified(|present: &mut BTreeMap<String, LabPorts>| {
                        let before = present.len();
                        present.retain(|name, _| watched.contains_key(name));
                        present.len() != before
                    });
                    for (name, folder) in labs {
                        watched.entry(name.clone()).or_insert_with(|| {
                            let socket = crate::paths::lab_ports_dir_in(runtime, &name).join(LIST);
                            let (present, opened) = (present.clone(), opened.subscribe());
                            let lab = LabPorts {
                                name,
                                folder: folder.clone(),
                                wanted: Vec::new(),
                            };
                            let task = tokio::spawn(async move {
                                if let Err(error) = follow(&socket, lab, &present, opened).await {
                                    debug!("no forwards from {}: {error:#}", socket.display());
                                }
                            });
                            (folder, Task(task))
                        });
                    }
                }
                // The next round does it.
                Err(error) => debug!("cannot look for labs: {error:#}"),
            }
            sleep(LOOK).await;
        }
    };
    let tell = async {
        let mut present = present.subscribe();
        loop {
            let labs: Vec<LabPorts> = present.borrow_and_update().values().cloned().collect();
            send_message(&mut to_client, &serde_json::to_vec(&labs)?).await?;
            present.changed().await?;
        }
    };
    let hear = async {
        while let Some(message) = read_message(&mut from_client).await? {
            opened.send_replace(serde_json::from_slice::<Vec<Opened>>(&message)?);
        }
        Ok(())
    };
    tokio::select! {
        () = find => Ok(()),
        result = tell => result,
        result = hear => result,
    }
}

/// The socket of a lab daemon for its list, beside those of the forwards.
pub(crate) const LIST: &str = "list";

/// One lab, for as long as its daemon runs.
async fn follow(
    socket: &Path,
    mut lab: LabPorts,
    present: &watch::Sender<BTreeMap<String, LabPorts>>,
    mut opened: watch::Receiver<Vec<Opened>>,
) -> Result<()> {
    let stream = UnixStream::connect(socket).await?;
    let (mut from_lab, mut to_lab) = stream.into_split();
    // The ones of this lab. The client answers for all labs together.
    let own = watch::Sender::new(Vec::new());
    let hear = async {
        while let Some(message) = read_message(&mut from_lab).await? {
            lab.wanted = serde_json::from_slice::<Vec<Wanted>>(&message)?;
            own.send_replace(lab.wanted.iter().map(|wanted| wanted.id).collect());
            present.send_modify(|present| {
                present.insert(lab.name.clone(), lab.clone());
            });
        }
        anyhow::Ok(())
    };
    let tell = async {
        let mut ids = own.subscribe();
        let mut last = Vec::new();
        loop {
            let answers: Vec<Opened> = {
                let ids: &Vec<u64> = &ids.borrow_and_update();
                let opened = opened.borrow_and_update();
                let is_own = |opened: &&Opened| ids.contains(&opened.id);
                opened.iter().filter(is_own).cloned().collect()
            };
            if answers != last {
                send_message(&mut to_lab, &serde_json::to_vec(&answers)?).await?;
                last = answers;
            }
            tokio::select! {
                changed = ids.changed() => changed?,
                changed = opened.changed() => changed?,
            }
        }
    };
    tokio::select! {
        result = hear => result,
        result = tell => result,
    }
}

/// One connection to a port of the client.
pub(crate) async fn carry(incoming: Incoming, runtime: &Path) {
    let Some((lab, id)) = from_address(incoming.data()) else {
        return incoming.refuse(RefuseCode::NotAllowed, "this is no name of a forward");
    };
    let socket = crate::paths::lab_ports_dir_in(runtime, lab).join(file_name(id));
    let mut guest = match UnixStream::connect(&socket).await {
        Ok(guest) => guest,
        Err(error) => {
            debug!("no forward at {}: {error}", socket.display());
            return incoming.refuse(RefuseCode::NotAllowed, "this forward is not there now");
        }
    };
    let mut channel = incoming.accept();
    let _ = copy_bidirectional_with_sizes(&mut channel, &mut guest, PIECE, PIECE).await;
}

/// The socket of a forward.
pub(crate) fn file_name(id: u64) -> String {
    format!("{id:016x}")
}

/// The labs in the registry that this client has started.
pub(crate) fn labs_of(client: &crate::client_paths::Client) -> Result<Labs> {
    let registry = crate::supervisor::registry::Registry::load().context("reading the labs")?;
    let labs = registry.labs().iter();
    Ok(labs
        .filter_map(|lab| Some((lab.name.clone(), client.at_client(&lab.root)?)))
        .collect())
}
