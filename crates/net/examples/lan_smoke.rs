//! Exercise the production pairing, share acceptance and transfer over LAN.
//! All data and identities are created under a temporary directory.

use std::{
    fs,
    thread::sleep,
    time::{Duration, Instant},
};

use rustsync_net::{
    anyhow::{Context, Result},
    Node, NodeOptions, PairingView,
};

fn wait(label: &str, condition: impl Fn() -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    while !condition()? {
        if start.elapsed() > Duration::from_secs(60) {
            rustsync_net::anyhow::bail!("{label} timed out");
        }
        sleep(Duration::from_millis(200));
    }
    println!("{label} in {:.1}s", start.elapsed().as_secs_f64());
    Ok(())
}

fn main() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let node = |name: &str| {
        Node::start(NodeOptions {
            data_dir: temp.path().join(name),
            default_name: name.to_owned(),
            local_only: true,
        })
    };
    let left = node("left")?;
    let right = node("right")?;
    let result = (|| {
        let code = left.start_pairing()?;
        right.join_pairing(&code)?;
        wait("pair devices", || {
            let a = left.snapshot();
            let b = right.snapshot();
            for status in [&a.pairing, &b.pairing] {
                if let PairingView::Failed(error) = status {
                    rustsync_net::anyhow::bail!("{error}");
                }
            }
            Ok(matches!(a.pairing, PairingView::Done { .. })
                && matches!(b.pairing, PairingView::Done { .. }))
        })?;
        let source = temp.path().join("source");
        let destination = temp.path().join("received");
        let received = destination.join("source (2)");
        let unrelated = destination.join("source").join("keep-local.txt");
        fs::create_dir_all(&source)?;
        fs::create_dir_all(unrelated.parent().unwrap())?;
        fs::write(&unrelated, b"private content")?;
        let fixture: Vec<_> = (0..2_500_000).map(|i| (i % 173) as u8).collect();
        fs::write(source.join("Tài liệu.bin"), &fixture)?;
        let id = left.add_folder(&source, None)?;
        left.share_folder(&id, &right.device_id(), true)?;
        wait("see folder offer", || {
            Ok(right
                .snapshot()
                .offers
                .iter()
                .any(|offer| offer.folder_id == id))
        })?;
        right.accept_offer(&id, &left.device_id(), &destination)?;
        wait("verify 2.5 MB transfer", || {
            Ok(fs::read(received.join("Tài liệu.bin")).is_ok_and(|data| data == fixture))
        })?;
        rustsync_net::anyhow::ensure!(fs::read(&unrelated)? == b"private content");
        rustsync_net::anyhow::ensure!(!destination.join("Tài liệu.bin").exists());
        rustsync_net::anyhow::ensure!(!source.join("keep-local.txt").exists());
        fs::write(received.join("reply.txt"), b"two-way sync")?;
        wait("verify reverse transfer", || {
            Ok(fs::read(source.join("reply.txt")).is_ok_and(|data| data == b"two-way sync"))
        })?;
        fs::remove_file(received.join("Tài liệu.bin"))?;
        wait("verify incoming delete", || {
            Ok(!source.join("Tài liệu.bin").exists())
        })?;
        let item = left
            .trash()
            .into_iter()
            .find(|t| t.path == "Tài liệu.bin")
            .context("missing restorable version")?;
        left.restore(&item.folder_id, &item.day, &item.path)?;
        wait("verify restored file on both peers", || {
            Ok(fs::read(received.join("Tài liệu.bin")).is_ok_and(|data| data == fixture))
        })?;
        Ok(())
    })();
    left.shutdown();
    right.shutdown();
    result
}
