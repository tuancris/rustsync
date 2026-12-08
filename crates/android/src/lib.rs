#[cfg(target_os = "android")]
mod android {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use jni::objects::{JClass, JString};
    use jni::sys::jstring;
    use jni::JNIEnv;
    use rustsync_net::{Node, NodeOptions};
    use serde_json::json;

    static NODE: Mutex<Option<Node>> = Mutex::new(None);

    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_start(
        mut env: JNIEnv<'_>,
        _class: JClass<'_>,
        data: JString<'_>,
        name: JString<'_>,
    ) -> jstring {
        let result = (|| -> Result<(), String> {
            let mut node = NODE.lock().map_err(|e| e.to_string())?;
            if node.is_none() {
                let data: String = env.get_string(&data).map_err(|e| e.to_string())?.into();
                let default_name = env.get_string(&name).map_err(|e| e.to_string())?.into();
                *node = Some(
                    Node::start(NodeOptions {
                        data_dir: PathBuf::from(data),
                        default_name,
                        local_only: false,
                    })
                    .map_err(|e| format!("{e:#}"))?,
                );
            }
            Ok(())
        })();
        let text = match result {
            Ok(()) => json!({"ok": true}),
            Err(error) => json!({"ok": false, "error": error}),
        };
        to_java(&env, &text.to_string())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_request(
        mut env: JNIEnv<'_>,
        _class: JClass<'_>,
        request: JString<'_>,
    ) -> jstring {
        let result = (|| {
            let request: String = env.get_string(&request).map_err(|e| e.to_string())?.into();
            let node = NODE
                .lock()
                .map_err(|e| e.to_string())?
                .clone()
                .ok_or("RustSync has not started")?;
            Ok::<_, String>(node.command(&request))
        })();
        let text = result.unwrap_or_else(|error| json!({"ok": false, "error": error}).to_string());
        to_java(&env, &text)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_stop(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
    ) {
        if let Ok(mut node) = NODE.lock() {
            if let Some(node) = node.take() {
                node.shutdown();
            }
        }
    }

    fn to_java(env: &JNIEnv<'_>, text: &str) -> jstring {
        env.new_string(text)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut())
    }
}
