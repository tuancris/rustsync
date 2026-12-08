//! Pairing with a short code, no account and no server of our own.
//!
//! The hosting device shows a 26-character invitation (128 bits). Both sides derive
//! from it a temporary Ed25519 key. The host starts a throwaway endpoint with
//! that key; the joining device dials the matching public key (found through
//! iroh's address lookup: mDNS on the LAN, DNS on the Internet). Only someone
//! who knows the code can own that key, so the QUIC/TLS handshake already
//! proves the joiner reached the right host. Inside the connection both
//! sides also prove knowledge of the code with a keyed BLAKE3 hash bound to
//! their real device ids, then store each other as trusted devices.
//! A code works once and expires after 10 minutes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use iroh::{EndpointAddr, SecretKey};
use rustsync_core::id::{base32, BASE32};
use rustsync_core::DeviceId;

use crate::api::{EventKind, PairingView};
use crate::node::{bind_endpoint, device_of, Inner};
use crate::proto::*;

const CODE_LEN: usize = 26;
const VALID_FOR: Duration = Duration::from_secs(10 * 60);

pub fn new_code() -> String {
    let bytes: [u8; 16] = rand::random();
    let encoded = base32(&bytes);
    (0..CODE_LEN)
        .step_by(5)
        .map(|i| &encoded[i..(i + 5).min(CODE_LEN)])
        .collect::<Vec<_>>()
        .join("-")
}

/// Accepts what people type: lowercase, spaces, dashes, O for 0, I/L for 1.
pub fn normalize(code: &str) -> Option<String> {
    let mut out = String::new();
    for c in code.chars() {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            'U' => 'V',
            ' ' | '-' | '_' => continue,
            c => c,
        };
        if !c.is_ascii() || !BASE32.contains(&(c as u8)) || out.len() == CODE_LEN {
            return None;
        }
        out.push(c);
    }
    (out.len() == CODE_LEN).then_some(out)
}

fn endpoint_key(code: &str) -> SecretKey {
    SecretKey::from_bytes(&blake3::derive_key(
        "rustsync pairing endpoint v1",
        code.as_bytes(),
    ))
}

fn proof(code: &str, role: &[u8], a: &[u8; 32], b: &[u8; 32]) -> [u8; 32] {
    let key = blake3::derive_key("rustsync pairing proof v1", code.as_bytes());
    let mut h = blake3::Hasher::new_keyed(&key);
    h.update(role);
    h.update(a);
    h.update(b);
    *h.finalize().as_bytes()
}

fn set_state(inner: &Inner, state: PairingView) {
    inner.state.lock().unwrap().pairing = state;
    inner.changed();
}

pub(crate) fn start_host(inner: &Arc<Inner>) -> Result<String> {
    let display = new_code();
    let code = normalize(&display).unwrap();
    let expires = rustsync_core::now_ms() + VALID_FOR.as_millis() as i64;
    let task = {
        let inner = inner.clone();
        let code = code.clone();
        inner.handle.clone().spawn(async move {
            let result = tokio::time::timeout(VALID_FOR, host(&inner, &code)).await;
            let state = match result {
                Ok(Ok(name)) => PairingView::Done { device: name },
                Ok(Err(e)) => PairingView::Failed(format!("{e:#}")),
                Err(_) => PairingView::Failed("code expired".into()),
            };
            set_state(&inner, state);
        })
    };
    let mut st = inner.state.lock().unwrap();
    if let Some(old) = st.pairing_task.replace(task) {
        old.abort();
    }
    st.pairing = PairingView::Hosting {
        code: display.clone(),
        expires,
    };
    drop(st);
    inner.changed();
    Ok(display)
}

async fn host(inner: &Arc<Inner>, code: &str) -> Result<String> {
    let ep = bind_endpoint(
        endpoint_key(code),
        vec![PAIR_ALPN.to_vec()],
        inner.local_only,
    )
    .await?;
    let pair_id = *ep.id().as_bytes();
    let result = async {
        let incoming = ep
            .accept()
            .await
            .ok_or_else(|| anyhow!("pairing stopped"))?;
        let conn = incoming.await?;
        let joiner = device_of(&conn.remote_id());
        let (mut send, mut recv) = conn.accept_bi().await?;
        let join: PairJoin =
            tokio::time::timeout(Duration::from_secs(30), read_frame(&mut recv)).await??;
        if join.proof != proof(code, b"join", &joiner.0, &pair_id) {
            conn.close(3u32.into(), b"wrong code");
            bail!("the other device used a wrong code");
        }
        let my_name = inner.state.lock().unwrap().config.device_name.clone();
        let name = clean_name(&join.name);
        inner.trust(joiner, &name)?;
        let welcome = PairWelcome {
            id: inner.me.0,
            name: my_name,
            proof: proof(code, b"host", &inner.me.0, &joiner.0),
        };
        write_frame(&mut send, &welcome).await?;
        send.finish()?;
        let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
        Ok::<_, anyhow::Error>((joiner, name))
    }
    .await;
    ep.close().await;
    let (joiner, name) = result?;
    after_pairing(inner, joiner, &name);
    Ok(name)
}

pub(crate) fn start_join(inner: &Arc<Inner>, typed: &str) -> Result<()> {
    let code = normalize(typed)
        .ok_or_else(|| anyhow!("enter the complete 26-character invitation code"))?;
    let task = {
        let inner = inner.clone();
        inner.handle.clone().spawn(async move {
            let state = match join(&inner, &code).await {
                Ok(name) => PairingView::Done { device: name },
                Err(e) => PairingView::Failed(format!("{e:#}")),
            };
            set_state(&inner, state);
        })
    };
    let mut st = inner.state.lock().unwrap();
    if let Some(old) = st.pairing_task.replace(task) {
        old.abort();
    }
    st.pairing = PairingView::Joining;
    drop(st);
    inner.changed();
    Ok(())
}

async fn join(inner: &Arc<Inner>, code: &str) -> Result<String> {
    let target = endpoint_key(code).public();
    if device_of(&target) == inner.me {
        bail!("that is this device's own code");
    }
    // The host's address may take a few seconds to be published.
    let mut last = anyhow!("device not found");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    let conn = loop {
        match tokio::time::timeout(
            Duration::from_secs(20),
            inner
                .endpoint
                .connect(EndpointAddr::from(target), PAIR_ALPN),
        )
        .await
        {
            Ok(Ok(conn)) => break conn,
            Ok(Err(e)) => last = e.into(),
            Err(_) => last = anyhow!("no answer"),
        }
        if tokio::time::Instant::now() > deadline {
            return Err(last.context("could not reach the device showing this code; check the code and that both devices are online"));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    let my_name = inner.state.lock().unwrap().config.device_name.clone();
    let (mut send, mut recv) = conn.open_bi().await?;
    write_frame(
        &mut send,
        &PairJoin {
            name: my_name,
            proof: proof(code, b"join", &inner.me.0, target.as_bytes()),
        },
    )
    .await?;
    send.finish()?;
    let welcome: PairWelcome = tokio::time::timeout(Duration::from_secs(30), read_frame(&mut recv))
        .await
        .map_err(|_| anyhow!("the other device did not answer"))?
        .map_err(|_| anyhow!("the other device rejected the code"))?;
    conn.close(0u32.into(), b"done");
    if welcome.proof != proof(code, b"host", &welcome.id, &inner.me.0) {
        bail!("pairing answer could not be verified");
    }
    let host = DeviceId(welcome.id);
    let name = clean_name(&welcome.name);
    inner.trust(host, &name)?;
    after_pairing(inner, host, &name);
    Ok(name)
}

fn clean_name(name: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    if n.trim().is_empty() {
        "Device".into()
    } else {
        n.trim().to_string()
    }
}

fn after_pairing(inner: &Arc<Inner>, _peer: DeviceId, name: &str) {
    inner.push_event(EventKind::Paired, "", "", name, "");
    inner.changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_normalize() {
        for _ in 0..50 {
            let c = new_code();
            assert_eq!(c.len(), 31);
            assert_eq!(normalize(&c).unwrap(), c.replace('-', ""));
            assert_eq!(normalize(&c.to_lowercase()).unwrap(), c.replace('-', ""));
        }
        assert_eq!(
            normalize("o0o0o-iilll-00000-00000-00000-0").unwrap(),
            "00000111110000000000000000"
        );
        assert!(normalize("İOOOO-00000-00000-00000-00000-0").is_none());
        assert!(normalize("short").is_none());
        assert!(normalize("K7Q2M-9XA4T!").is_none());
    }

    #[test]
    fn proofs_bind_roles_and_ids() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        assert_ne!(
            proof("AAAAAAAAAA", b"join", &a, &b),
            proof("AAAAAAAAAB", b"join", &a, &b)
        );
        assert_ne!(
            proof("AAAAAAAAAA", b"join", &a, &b),
            proof("AAAAAAAAAA", b"host", &a, &b)
        );
        assert_ne!(
            proof("AAAAAAAAAA", b"join", &a, &b),
            proof("AAAAAAAAAA", b"join", &b, &a)
        );
    }
}
