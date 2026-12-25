use std::fs;
use std::process::Command;

use calcit_bindgen::{
    IMPORT_WIT_OUTPUT_FILE, ImportWitOptions, ImportWitTarget, import_wit_to_directory,
    render_calcit_from_wit_str,
};

const COMPREHENSIVE_WIT: &str = r#"
package demo:cloud@0.1.0;

interface types {
    /// Structured metadata record preserving declaration order.
    record item-meta {
        flag: bool,
        b8: u8,
        b16: u16,
        b32: u32,
        b64: u64,
        i8: s8,
        i16: s16,
        i32: s32,
        i64: s64,
        r32: f32,
        r64: f64,
        marker: char,
        label: string,
        raw-bytes: list<u8>,
        tags: list<string>,
        note: option<string>,
        pair: tuple<u32, string>,
        perms: permissions,
    }

    flags permissions {
        read,
        write,
        admin,
    }

    enum status {
        ready,
        busy,
        closed,
    }

    variant audit-event {
        ping,
        note(string),
        metric(tuple<u32, f64>),
    }
}

interface store {
    use types.{item-meta, status, audit-event};

    /// Opaque key-value bucket handle.
    resource bucket {
        constructor(name: string);
        get: func(key: string) -> option<list<u8>>;
        put: func(key: string, value: list<u8>) -> result<_, status>;
        open: static func(name: string) -> result<bucket, status>;
        fetch-async: async func(key: string) -> result<option<item-meta>, status>;
    }

    ping: func() -> status;
    record-event: func(ev: audit-event) -> result<tuple<u32, bool>, string>;
    inspect-bucket: func(b: borrow<bucket>) -> string;
    consume-bucket: func(b: bucket, reason: string) -> u32;
    sync-all: async func() -> result<_, status>;
}

world plugin-host {
    import store;
}
"#;

#[test]
fn generates_valid_deterministic_calcit_bindings_for_all_supported_wit_constructs() {
    let options = ImportWitOptions {
        target: ImportWitTarget::Interface("demo:cloud/store@0.1.0".to_owned()),
        namespace: "app.wit.store".to_owned(),
    };

    let first = render_calcit_from_wit_str("cloud.wit", COMPREHENSIVE_WIT, &options).unwrap();
    let second = render_calcit_from_wit_str("cloud.wit", COMPREHENSIVE_WIT, &options).unwrap();
    assert_eq!(first, second, "import-wit output must be deterministic");

    assert_eq!(first.interfaces, vec!["demo:cloud/store@0.1.0".to_owned()]);
    assert_eq!(first.type_count, 4); // ItemMeta, Status, AuditEvent, Bucket
    assert_eq!(first.import_count, 10);

    // Must parse as valid Cirru EDN Snapshot.
    cirru_edn::parse(&first.source).expect("generated Snapshot must be valid Cirru EDN");

    let src = &first.source;
    // Never emit Dynamic fallback.
    assert!(!src.contains("Dynamic"), "must not emit Dynamic:\n{src}");

    // Verify nominal record preserves exact WIT declaration order & exact widths.
    assert!(
        src.contains(
            "defstruct ItemMeta (:flag Bool) (:b8 UInt8) (:b16 UInt16) (:b32 UInt32) (:b64 UInt64) (:i8 Int8) (:i16 Int16) (:i32 Int32) (:i64 Int64) (:r32 Float32) (:r64 Float64) (:marker Char) (:label String) (:raw-bytes Buffer) (:tags (List String)) (:note (Option String)) (:pair (Tuple UInt32 String)) (:perms UInt8)"
        ),
        "unexpected ItemMeta struct:\n{src}"
    );
    assert!(src.contains(":schema $ quote StructDef"), "{src}");

    // Verify enum preserves exact WIT case order.
    assert!(
        src.contains("defenum Status (:ready) (:busy) (:closed)"),
        "unexpected Status enum:\n{src}"
    );
    assert!(src.contains(":schema $ quote EnumDef"), "{src}");

    // Verify variant preserves exact WIT case order with zero-payload and payload cases.
    assert!(
        src.contains("defenum AuditEvent (:ping) (:note String) (:metric (Tuple UInt32 Float64))"),
        "unexpected AuditEvent variant:\n{src}"
    );

    // Verify WIT resource handle struct and metadata.
    assert!(src.contains("defstruct Bucket"), "{src}");
    assert!(
        src.contains(
            ":ffi $ {} (:wasm $ {} (:interface |demo:cloud/store@0.1.0) (:resource |bucket))"
        ),
        "missing resource FFI metadata:\n{src}"
    );

    // Verify resource constructor, method, static, and async method.
    assert!(
        src.contains(
            "defwasm-import bucket-new (name) |demo:cloud/store@0.1.0 |[constructor]bucket"
        ),
        "{src}"
    );
    assert!(
        src.contains(":schema $ quote $ Fn String (-> app.wit.store/Bucket)"),
        "{src}"
    );
    assert!(
        src.contains(
            "defwasm-import bucket-get (self key) |demo:cloud/store@0.1.0 |[method]bucket.get"
        ),
        "{src}"
    );
    assert!(
        src.contains(":schema $ quote $ Fn app.wit.store/Bucket String (-> (Option Buffer))"),
        "{src}"
    );
    assert!(
        src.contains(
            "defwasm-import bucket-put (self key value) |demo:cloud/store@0.1.0 |[method]bucket.put"
        ),
        "{src}"
    );
    assert!(
        src.contains(":schema $ quote $ Fn app.wit.store/Bucket String Buffer (-> (Result Unit app.wit.store/Status))"),
        "{src}"
    );
    assert!(
        src.contains(
            "defwasm-import bucket-open (name) |demo:cloud/store@0.1.0 |[static]bucket.open"
        ),
        "{src}"
    );
    assert!(
        src.contains(
            ":schema $ quote $ Fn String (-> (Result app.wit.store/Bucket app.wit.store/Status))"
        ),
        "{src}"
    );
    assert!(
        src.contains("defwasm-import bucket-fetch-async (self key) |demo:cloud/store@0.1.0 |[method]bucket.fetch-async"),
        "{src}"
    );
    assert!(
        src.contains(":schema $ quote $ Fn app.wit.store/Bucket String (-> (Result (Option app.wit.store/ItemMeta) app.wit.store/Status)) (:async)"),
        "{src}"
    );

    // Verify freestanding sync & async imports and `:own-params` for owned resource parameter.
    assert!(
        src.contains("defwasm-import ping () |demo:cloud/store@0.1.0 |ping"),
        "{src}"
    );
    assert!(
        src.contains("defwasm-import inspect-bucket (b) |demo:cloud/store@0.1.0 |inspect-bucket"),
        "{src}"
    );
    assert!(
        src.contains(
            "defwasm-import consume-bucket (b reason) |demo:cloud/store@0.1.0 |consume-bucket"
        ),
        "{src}"
    );
    assert!(
        src.contains(":ffi $ {} (:wasm $ {} (:own-params $ [] 0))"),
        "expected :own-params for consume-bucket:\n{src}"
    );
    assert!(
        src.contains("defwasm-import sync-all () |demo:cloud/store@0.1.0 |sync-all"),
        "{src}"
    );
    assert!(
        src.contains(":schema $ quote $ Fn (-> (Result Unit app.wit.store/Status)) (:async)"),
        "{src}"
    );
}

#[test]
fn supports_world_target_and_cross_interface_resource_origin() {
    let wit = r#"
package demo:multi@0.2.0;

interface auth {
    resource token {
        id: func() -> string;
    }
}

interface svc {
    use auth.{token};
    verify: func(tok: borrow<token>) -> bool;
}

world app {
    import auth;
    import svc;
}
"#;
    let rendered = render_calcit_from_wit_str(
        "multi.wit",
        wit,
        &ImportWitOptions {
            target: ImportWitTarget::World("app".to_owned()),
            namespace: "demo.bindings".to_owned(),
        },
    )
    .unwrap();

    cirru_edn::parse(&rendered.source).expect("valid Cirru EDN");
    assert_eq!(
        rendered.interfaces,
        vec![
            "demo:multi/auth@0.2.0".to_owned(),
            "demo:multi/svc@0.2.0".to_owned()
        ]
    );
    assert_eq!(rendered.type_count, 1);
    assert_eq!(rendered.import_count, 2);
    assert!(
        rendered.source.contains(
            ":ffi $ {} (:wasm $ {} (:interface |demo:multi/auth@0.2.0) (:resource |token))"
        ),
        "{}",
        rendered.source
    );
    assert!(
        rendered
            .source
            .contains("defwasm-import verify (tok) |demo:multi/svc@0.2.0 |verify"),
        "{}",
        rendered.source
    );
}

#[test]
fn rejects_unsupported_wit_constructs_with_clear_diagnostics() {
    let stream_wit = r#"
package demo:bad@0.1.0;
interface s {
    pull: async func() -> stream<u8>;
}
"#;
    let err = render_calcit_from_wit_str(
        "stream.wit",
        stream_wit,
        &ImportWitOptions {
            target: ImportWitTarget::Interface("demo:bad/s@0.1.0".to_owned()),
            namespace: "demo.bad".to_owned(),
        },
    )
    .unwrap_err();
    assert!(err.contains("stream"), "unexpected error: {err}");

    let future_wit = r#"
package demo:bad@0.1.0;
interface f {
    wait: async func() -> future<string>;
}
"#;
    let err = render_calcit_from_wit_str(
        "future.wit",
        future_wit,
        &ImportWitOptions {
            target: ImportWitTarget::Interface("demo:bad/f@0.1.0".to_owned()),
            namespace: "demo.bad".to_owned(),
        },
    )
    .unwrap_err();
    assert!(err.contains("future"), "unexpected error: {err}");

    let wide_flags_wit = r#"
package demo:bad@0.1.0;
interface fl {
    flags huge {
        bit0, bit1, bit2, bit3, bit4, bit5, bit6, bit7,
        bit8, bit9, bit10, bit11, bit12, bit13, bit14, bit15,
        bit16, bit17, bit18, bit19, bit20, bit21, bit22, bit23,
        bit24, bit25, bit26, bit27, bit28, bit29, bit30, bit31,
        bit32,
    }
    check: func(v: huge) -> bool;
}
"#;
    let err = render_calcit_from_wit_str(
        "flags.wit",
        wide_flags_wit,
        &ImportWitOptions {
            target: ImportWitTarget::Interface("demo:bad/fl@0.1.0".to_owned()),
            namespace: "demo.bad".to_owned(),
        },
    )
    .unwrap_err();
    assert!(err.contains("32-bit flags"), "unexpected error: {err}");

    let bare_world_fn = r#"
package demo:bad@0.1.0;
world w {
    import bare: func() -> u32;
}
"#;
    let err = render_calcit_from_wit_str(
        "world.wit",
        bare_world_fn,
        &ImportWitOptions {
            target: ImportWitTarget::World("w".to_owned()),
            namespace: "demo.bad".to_owned(),
        },
    )
    .unwrap_err();
    assert!(
        err.contains("bare world-level function import"),
        "unexpected error: {err}"
    );

    let colliding_world = r#"
package demo:collide@0.1.0;
interface a {
    get: func() -> u32;
}
interface b {
    get: func() -> string;
}
world both {
    import a;
    import b;
}
"#;
    let err = render_calcit_from_wit_str(
        "collide.wit",
        colliding_world,
        &ImportWitOptions {
            target: ImportWitTarget::World("both".to_owned()),
            namespace: "demo.collide".to_owned(),
        },
    )
    .unwrap_err();
    assert!(err.contains("collides"), "unexpected error: {err}");
    assert!(err.contains("--interface"), "unexpected error: {err}");
}

#[test]
fn cli_import_wit_writes_deterministic_bindings_file() {
    let dir = tempfile::tempdir().unwrap();
    let wit_file = dir.path().join("cloud.wit");
    fs::write(&wit_file, COMPREHENSIVE_WIT).unwrap();

    let out_iface = dir.path().join("out-iface");
    let output = Command::new(env!("CARGO_BIN_EXE_calcit-bindgen"))
        .args([
            "import-wit",
            wit_file.to_str().unwrap(),
            "--interface",
            "demo:cloud/store@0.1.0",
            "--ns",
            "app.wit.store",
            "--out",
            out_iface.to_str().unwrap(),
        ])
        .output()
        .expect("run calcit-bindgen import-wit");
    assert!(
        output.status.success(),
        "cli failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("generated Calcit WIT bindings"),
        "unexpected stdout: {stdout}"
    );

    let written = fs::read_to_string(out_iface.join(IMPORT_WIT_OUTPUT_FILE)).unwrap();
    cirru_edn::parse(&written).expect("written bindings.cirru must be valid Cirru EDN");

    // Re-running via library API with the same target produces byte-for-byte identical output.
    let out_lib = dir.path().join("out-lib");
    let result = import_wit_to_directory(
        &wit_file,
        &ImportWitOptions {
            target: ImportWitTarget::Interface("demo:cloud/store@0.1.0".to_owned()),
            namespace: "app.wit.store".to_owned(),
        },
        &out_lib,
    )
    .unwrap();
    let written_repeat = fs::read_to_string(&result.output_path).unwrap();
    assert_eq!(written, written_repeat);

    // Running CLI with --world also succeeds and emits valid Cirru EDN.
    let out_world = dir.path().join("out-world");
    let world_output = Command::new(env!("CARGO_BIN_EXE_calcit-bindgen"))
        .args([
            "import-wit",
            wit_file.to_str().unwrap(),
            "--world",
            "plugin-host",
            "--ns",
            "app.wit.store",
            "--out",
            out_world.to_str().unwrap(),
        ])
        .output()
        .expect("run calcit-bindgen import-wit --world");
    assert!(
        world_output.status.success(),
        "world cli failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&world_output.stdout),
        String::from_utf8_lossy(&world_output.stderr)
    );
    let written_world = fs::read_to_string(out_world.join(IMPORT_WIT_OUTPUT_FILE)).unwrap();
    cirru_edn::parse(&written_world).expect("world bindings.cirru must be valid Cirru EDN");
    assert!(written_world.contains("defwasm-import bucket-new"));

    // Missing both --interface and --world fails cleanly.
    let bad = Command::new(env!("CARGO_BIN_EXE_calcit-bindgen"))
        .args([
            "import-wit",
            wit_file.to_str().unwrap(),
            "--ns",
            "app.wit.store",
            "--out",
            out_iface.to_str().unwrap(),
        ])
        .output()
        .expect("run calcit-bindgen import-wit missing target");
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        stderr.contains("--interface") && stderr.contains("--world"),
        "unexpected stderr: {stderr}"
    );
}
