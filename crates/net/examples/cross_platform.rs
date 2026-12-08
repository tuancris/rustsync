//! Intentional fixture identities for isolated Windows ↔ macOS CI runs.
#[cfg(not(feature = "test-fixtures"))]
fn main() {
    panic!("enable the test-fixtures feature to run this example");
}

#[cfg(feature = "test-fixtures")]
fn main() -> rustsync_net::anyhow::Result<()> {
    use rustsync_net::core::{id::hex, FolderId};
    use rustsync_net::{
        anyhow::{bail, Context},
        Node, NodeOptions,
    };
    use std::{
        fs,
        path::Path,
        thread::sleep,
        time::{Duration, Instant},
    };

    fn wait(
        node: &Node,
        label: &str,
        condition: impl Fn() -> bool,
    ) -> rustsync_net::anyhow::Result<()> {
        let start = Instant::now();
        while !condition() {
            if start.elapsed() > Duration::from_secs(480) {
                bail!(
                    "{label} timed out: {}",
                    serde_json::to_string(&node.snapshot())?
                );
            }
            sleep(Duration::from_millis(500));
        }
        println!("{label} in {:.1}s", start.elapsed().as_secs_f64());
        Ok(())
    }

    let job = std::env::var("RUSTSYNC_TEST_RUN").context("missing CI run label")?;
    let side = std::env::var("RUSTSYNC_TEST_SIDE")?;
    let other = match side.as_str() {
        "windows" => "macos",
        "macos" => "windows",
        _ => bail!("unknown runner"),
    };
    std::env::set_var("RUSTSYNC_SECRET_KEY", format!("{job}-{side}"));
    let other_key = iroh::SecretKey::from_bytes(&blake3::derive_key(
        "rustsync test identity v1",
        format!("{job}-{other}").as_bytes(),
    ));
    let digest = blake3::hash(job.as_bytes());
    let folder = FolderId(digest.as_bytes()[..16].try_into()?);
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("folder");
    let metadata = root.join(".rustsync");
    fs::create_dir_all(&metadata)?;
    fs::write(metadata.join("folder-id"), folder.hex())?;
    let payload = |platform: &str| {
        let mut content = format!("RustSync cross-platform test from {platform}\n").into_bytes();
        content.extend((0..512_000).map(|i| (i % 239) as u8));
        content
    };
    let source_name = |platform: &str| format!("{platform} Tiếng Việt.bin");
    let matching_file = |root: &Path, platform: &str| {
        let name = source_name(platform);
        // APFS may expose a decomposed spelling, while NTFS uses NFC.
        fs::read(root.join(name)).is_ok_and(|data| data == payload(platform))
    };
    fs::write(root.join(source_name(&side)), payload(&side))?;
    let node = Node::start(NodeOptions {
        data_dir: temp.path().join("state"),
        default_name: side.clone(),
        local_only: false,
    })?;
    let exercise = (|| {
        let remote = hex(other_key.public().as_bytes());
        node.add_device(&remote, other)?;
        let id = node.add_folder(&root, Some("CI fixture"))?;
        node.share_folder(&id, &remote, true)?;
        wait(&node, "verified remote payload byte for byte", || {
            matching_file(&root, other)
        })?;
        fs::write(root.join(format!("{side}.ack")), b"payload verified")?;
        wait(&node, "received remote acknowledgement", || {
            root.join(format!("{other}.ack")).exists()
        })?;
        fs::remove_file(root.join(source_name(&side)))?;
        wait(
            &node,
            "received remote deletion and restore-bin copy",
            || {
                !root.join(source_name(other)).exists()
                    && node
                        .trash()
                        .iter()
                        .any(|entry| entry.path.contains(other) && entry.path.ends_with(".bin"))
            },
        )?;
        fs::write(root.join(format!("{side}.done")), b"deletion verified")?;
        wait(&node, "remote peer independently verified deletion", || {
            root.join(format!("{other}.done")).exists()
        })?;
        sleep(Duration::from_secs(8));
        Ok(())
    })();
    node.shutdown();
    exercise
}
