#[cfg(target_os = "android")]
mod android {
    use std::ffi::CString;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::path::PathBuf;
    use std::sync::{Mutex, Once};

    use jni::objects::{JClass, JString};
    use jni::sys::jstring;
    use jni::JNIEnv;
    use rustsync_net::{Node, NodeOptions};
    use serde_json::json;

    static NODE: Mutex<Option<Node>> = Mutex::new(None);
    static HOOK: Once = Once::new();

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
    }

    fn log(text: &str) {
        let text = CString::new(text.replace('\0', " ")).unwrap_or_default();
        // 6 = ANDROID_LOG_ERROR
        unsafe { __android_log_write(6, b"RustSync\0".as_ptr(), text.as_ptr().cast()) };
    }

    fn install_hook() {
        HOOK.call_once(|| {
            std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));
        });
    }

    /// Runs `f`, turning both errors and panics into a JSON error reply.
    fn guarded(f: impl FnOnce() -> Result<String, String>) -> String {
        install_hook();
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(Ok(text)) => text,
            Ok(Err(error)) => {
                log(&error);
                json!({"ok": false, "error": error}).to_string()
            }
            Err(_) => json!({"ok": false, "error": "Internal error (see logcat tag RustSync)"})
                .to_string(),
        }
    }

    /// Registers the JavaVM and application context with `ndk-context`, which
    /// iroh's DNS resolver and network monitor read on Android. Must run
    /// before the node starts.
    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_initContext(
        env: JNIEnv<'_>,
        _class: JClass<'_>,
        context: jni::objects::JObject<'_>,
    ) {
        install_hook();
        // onCreate runs again on rotation; ndk-context only accepts one init.
        static CONTEXT: Once = Once::new();
        if CONTEXT.is_completed() {
            return;
        }
        let result = (|| -> jni::errors::Result<()> {
            let vm = env.get_java_vm()?;
            let global = env.new_global_ref(context)?;
            let ctx = global.as_obj().as_raw();
            // The context must live for the whole process.
            std::mem::forget(global);
            CONTEXT.call_once(|| unsafe {
                ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), ctx.cast())
            });
            Ok(())
        })();
        if let Err(error) = result {
            log(&format!("initContext failed: {error}"));
        }
    }

    /// Gives rustls-platform-verifier the application context it needs to
    /// call Android's certificate verifier. Must run before any HTTPS request.
    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_init<'a>(
        mut env: jni22::EnvUnowned<'a>,
        _class: jni22::objects::JClass<'a>,
        context: jni22::objects::JObject<'a>,
    ) {
        install_hook();
        env.with_env(|env| -> Result<(), jni22::errors::Error> {
            rustls_platform_verifier::android::init_with_env(env, context)
        })
        .resolve::<jni22::errors::ThrowRuntimeExAndDefault>();
    }

    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_start(
        mut env: JNIEnv<'_>,
        _class: JClass<'_>,
        data: JString<'_>,
        name: JString<'_>,
    ) -> jstring {
        let data: Option<String> = env.get_string(&data).ok().map(Into::into);
        let name: Option<String> = env.get_string(&name).ok().map(Into::into);
        let text = guarded(|| {
            let mut node = NODE.lock().map_err(|e| e.to_string())?;
            if node.is_none() {
                *node = Some(
                    Node::start(NodeOptions {
                        data_dir: PathBuf::from(data.ok_or("invalid data directory")?),
                        default_name: name.unwrap_or_else(|| "Android".into()),
                        local_only: false,
                    })
                    .map_err(|e| format!("{e:#}"))?,
                );
            }
            Ok(json!({"ok": true}).to_string())
        });
        to_java(&env, &text)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_request(
        mut env: JNIEnv<'_>,
        _class: JClass<'_>,
        request: JString<'_>,
    ) -> jstring {
        let request: Option<String> = env.get_string(&request).ok().map(Into::into);
        let text = guarded(|| {
            let request = request.ok_or("invalid request")?;
            let node = NODE
                .lock()
                .map_err(|e| e.to_string())?
                .clone()
                .ok_or("RustSync has not started")?;
            Ok(node.command(&request))
        });
        to_java(&env, &text)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_rustsync_app_MainActivity_stop(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
    ) {
        let _ = catch_unwind(|| {
            if let Ok(mut node) = NODE.lock() {
                if let Some(node) = node.take() {
                    node.shutdown();
                }
            }
        });
    }

    fn to_java(env: &JNIEnv<'_>, text: &str) -> jstring {
        env.new_string(text)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut())
    }
}
