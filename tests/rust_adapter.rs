use std::fs;
use std::process::Command;
use std::slice;

use calcit_bindgen::{
    Declaration, Definition, DefinitionStatus, Document, FunctionSignature, GenerationBackend,
    Lowering, Parameter, RUST_BINDINGS_FILE, StructField, Type, generate_directory,
    generate_directory_with_backends, load_document,
};
use calcit_native_ffi::{
    BUFFER_PROTOCOL_VERSION, CalcitFfiBuffer, RESOURCE_TOKEN_FIELD, RESOURCE_TOKEN_STRUCT,
    buffer_status, encode_edn,
};
use cirru_edn::{Edn, EdnListView, EdnStructView};
use libloading::{Library, Symbol};

const MD5_INTERFACE: &str = "tests/fixtures/md5-interface.json";

#[test]
fn generated_md5_adapter_compiles_and_runs_through_a_real_dylib() {
    let document = load_document(MD5_INTERFACE).expect("load md5 interface");
    let root = tempfile::tempdir().expect("temporary directory");
    let generated = root.path().join("generated");
    generate_directory(&document, &generated).expect("generate Rust adapter");
    let bindings = fs::read_to_string(generated.join(RUST_BINDINGS_FILE))
        .expect("read generated Rust bindings");
    assert!(bindings.contains("calcit_native_ffi::export_edn_buffer_method_v1!"));
    assert!(!bindings.contains("todo!"));
    assert!(!bindings.contains("Dynamic"));

    let crate_root = root.path().join("md5-native");
    fs::create_dir_all(crate_root.join("src")).expect("create fixture crate");
    fs::write(
        crate_root.join("Cargo.toml"),
        r#"[package]
name = "calcit-bindgen-md5-native"
version = "0.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
calcit_native_ffi = "0.1.3"
cirru_edn = "0.8.0"
md5 = "0.7.0"
"#,
    )
    .expect("write fixture manifest");
    fs::write(crate_root.join("src/bindings.rs"), bindings).expect("write bindings");
    fs::write(
        crate_root.join("src/lib.rs"),
        r#"include!("bindings.rs");

struct Service;

impl CalcitStdFfi for Service {
    fn calcit_std_hash_md5(&self, arg0: String) -> Result<String, String> {
        Ok(format!("{:x}", md5::compute(arg0)))
    }
}

static SERVICE: Service = Service;
export_calcit_std_ffi!(SERVICE);
"#,
    )
    .expect("write fixture source");

    let build = Command::new(env!("CARGO"))
        .args(["build", "--offline", "--quiet"])
        .current_dir(&crate_root)
        .output()
        .expect("build generated dylib fixture");
    assert!(
        build.status.success(),
        "generated dylib failed to compile:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let library_path = crate_root
        .join("target/debug")
        .join(dynamic_library_name("calcit_bindgen_md5_native"));
    // SAFETY: the test loads the just-built fixture and resolves signatures
    // defined by calcit-native-ffi buffer ABI v1.
    unsafe {
        let library = Library::new(&library_path).expect("load generated dylib");
        let version: Symbol<'_, unsafe extern "C" fn() -> u32> = library
            .get(b"calcit_ffi_buffer_version\0")
            .expect("version symbol");
        assert_eq!(version(), BUFFER_PROTOCOL_VERSION);

        let md5: Symbol<'_, unsafe extern "C" fn(*const u8, usize, *mut CalcitFfiBuffer) -> i32> =
            library.get(b"md5_calcit_ffi_v1\0").expect("md5 symbol");
        let free: Symbol<'_, unsafe extern "C" fn(CalcitFfiBuffer)> = library
            .get(b"calcit_ffi_buffer_free\0")
            .expect("buffer free symbol");
        let request =
            encode_edn(&Edn::List(EdnListView(vec![Edn::str("hello")]))).expect("encode request");
        let mut output = CalcitFfiBuffer::empty();
        assert_eq!(
            md5(request.as_ptr(), request.len(), &mut output),
            buffer_status::OK
        );
        let response = slice::from_raw_parts(output.ptr, output.len).to_vec();
        free(output);
        let value = cirru_edn::parse(std::str::from_utf8(&response).expect("UTF-8 response"))
            .expect("parse response");
        assert_eq!(value, Edn::str("5d41402abc4b2a76b9719d911017c592"));
    }
}

#[test]
fn generated_native_v4_union_and_ffi_resource_adapter_compiles_and_round_trips() {
    let regex_ref = Type::Struct {
        id: "demo.regex/Regex".to_owned(),
        arguments: vec![],
    };
    let document = Document {
        version: 4,
        package: "demo.regex".to_owned(),
        package_version: "0.1.0".to_owned(),
        declarations: vec![
            Declaration::Struct {
                id: "demo.regex/Regex".to_owned(),
                namespace: "demo.regex".to_owned(),
                name: "Regex".to_owned(),
                type_parameters: vec![],
                fields: vec![
                    StructField {
                        name: "handle".to_owned(),
                        type_ir: Type::FfiResource,
                    },
                    StructField {
                        name: "source".to_owned(),
                        type_ir: Type::String,
                    },
                ],
            },
            Declaration::Union {
                id: "demo.regex/Pattern".to_owned(),
                namespace: "demo.regex".to_owned(),
                name: "Pattern".to_owned(),
                members: vec![Type::String, regex_ref.clone()],
            },
        ],
        definitions: vec![
            Definition {
                id: "demo.regex/compile-regex".to_owned(),
                namespace: "demo.regex".to_owned(),
                name: "compile-regex".to_owned(),
                doc: String::new(),
                logical_schema: String::new(),
                signature: Some(FunctionSignature {
                    parameters: vec![Parameter {
                        position: 0,
                        type_ir: Type::String,
                    }],
                    result: Type::Result {
                        ok: Box::new(regex_ref),
                        error: Box::new(Type::String),
                    },
                }),
                lowering: Lowering {
                    backend: Some("native".to_owned()),
                    target: None,
                    kind: Some("dylib-method".to_owned()),
                    symbol: Some("compile_regex".to_owned()),
                    invoke: Some("sync".to_owned()),
                    transport: Some("edn-buffer-v1".to_owned()),
                    raw: String::new(),
                },
                status: DefinitionStatus::Supported,
                diagnostic_codes: vec![],
            },
            Definition {
                id: "demo.regex/is-match".to_owned(),
                namespace: "demo.regex".to_owned(),
                name: "is-match".to_owned(),
                doc: String::new(),
                logical_schema: String::new(),
                signature: Some(FunctionSignature {
                    parameters: vec![
                        Parameter {
                            position: 0,
                            type_ir: Type::Union {
                                id: "demo.regex/Pattern".to_owned(),
                            },
                        },
                        Parameter {
                            position: 1,
                            type_ir: Type::String,
                        },
                    ],
                    result: Type::Bool,
                }),
                lowering: Lowering {
                    backend: Some("native".to_owned()),
                    target: None,
                    kind: Some("dylib-method".to_owned()),
                    symbol: Some("is_match".to_owned()),
                    invoke: Some("sync".to_owned()),
                    transport: Some("edn-buffer-v1".to_owned()),
                    raw: String::new(),
                },
                status: DefinitionStatus::Supported,
                diagnostic_codes: vec![],
            },
        ],
    };

    let root = tempfile::tempdir().expect("temporary directory");
    let generated = root.path().join("generated");
    generate_directory_with_backends(&document, &generated, &[GenerationBackend::Rust])
        .expect("generate v4 Rust adapter");
    let bindings = fs::read_to_string(generated.join(RUST_BINDINGS_FILE))
        .expect("read generated v4 Rust bindings");

    let crate_root = root.path().join("regex-native");
    fs::create_dir_all(crate_root.join("src")).expect("create fixture crate");
    fs::write(
        crate_root.join("Cargo.toml"),
        r#"[package]
name = "calcit-bindgen-regex-native"
version = "0.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
calcit_native_ffi = "0.1.3"
cirru_edn = "0.8.0"
"#,
    )
    .expect("write fixture manifest");
    fs::write(crate_root.join("src/bindings.rs"), bindings).expect("write bindings");
    fs::write(
        crate_root.join("src/lib.rs"),
        r#"include!("bindings.rs");

struct Service;

impl DemoRegexFfi for Service {
    fn demo_regex_compile_regex(&self, arg0: String) -> Result<Result<DemoRegexRegex, String>, String> {
        if arg0.is_empty() {
            Ok(Err("empty pattern".to_owned()))
        } else {
            Ok(Ok(DemoRegexRegex {
                handle: CalcitFfiResource { handle: 7, generation: 11 },
                source: arg0,
            }))
        }
    }

    fn demo_regex_is_match(&self, arg0: DemoRegexPattern, arg1: String) -> Result<bool, String> {
        match arg0 {
            DemoRegexPattern::String(pattern) => Ok(arg1.contains(&pattern)),
            DemoRegexPattern::DemoRegexRegex(regex) => {
                Ok(regex.handle.handle == 7 && regex.handle.generation == 11 && arg1.contains(&regex.source))
            }
        }
    }
}

static SERVICE: Service = Service;
export_demo_regex_ffi!(SERVICE);
"#,
    )
    .expect("write fixture source");

    let build = Command::new(env!("CARGO"))
        .args(["build", "--offline", "--quiet"])
        .current_dir(&crate_root)
        .output()
        .expect("build generated v4 dylib fixture");
    assert!(
        build.status.success(),
        "generated v4 dylib failed to compile:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let library_path = crate_root
        .join("target/debug")
        .join(dynamic_library_name("calcit_bindgen_regex_native"));
    unsafe {
        let library = Library::new(&library_path).expect("load generated v4 dylib");
        let compile: Symbol<
            '_,
            unsafe extern "C" fn(*const u8, usize, *mut CalcitFfiBuffer) -> i32,
        > = library
            .get(b"compile_regex_calcit_ffi_v1\0")
            .expect("compile_regex symbol");
        let is_match: Symbol<
            '_,
            unsafe extern "C" fn(*const u8, usize, *mut CalcitFfiBuffer) -> i32,
        > = library
            .get(b"is_match_calcit_ffi_v1\0")
            .expect("is_match symbol");
        let free: Symbol<'_, unsafe extern "C" fn(CalcitFfiBuffer)> = library
            .get(b"calcit_ffi_buffer_free\0")
            .expect("buffer free symbol");

        // 1. compile-regex returns Result::ok(Regex { handle: CalcitFfiResourceV1, source: "abc" })
        let req = encode_edn(&Edn::List(EdnListView(vec![Edn::str("abc")]))).expect("encode");
        let mut out = CalcitFfiBuffer::empty();
        assert_eq!(
            compile(req.as_ptr(), req.len(), &mut out),
            buffer_status::OK
        );
        let resp_bytes = slice::from_raw_parts(out.ptr, out.len).to_vec();
        free(out);
        let resp = cirru_edn::parse(std::str::from_utf8(&resp_bytes).expect("utf8"))
            .expect("parse compile response");
        let Edn::Enum(result_enum) = resp else {
            panic!("expected Result enum, got {resp:?}");
        };
        assert_eq!(result_enum.type_name.as_deref(), Some("Result"));
        assert_eq!(result_enum.variant.as_ref(), "ok");
        let regex_edn = result_enum.extra.into_iter().next().expect("ok payload");

        // 2. is-match accepts String member of Pattern union
        let req = encode_edn(&Edn::List(EdnListView(vec![
            Edn::str("abc"),
            Edn::str("xxabcxx"),
        ])))
        .expect("encode");
        let mut out = CalcitFfiBuffer::empty();
        assert_eq!(
            is_match(req.as_ptr(), req.len(), &mut out),
            buffer_status::OK
        );
        let resp_bytes = slice::from_raw_parts(out.ptr, out.len).to_vec();
        free(out);
        assert_eq!(
            cirru_edn::parse(std::str::from_utf8(&resp_bytes).expect("utf8")).expect("parse"),
            Edn::Bool(true)
        );

        // 3. is-match accepts Regex struct member (with FfiResource token) of Pattern union
        let req = encode_edn(&Edn::List(EdnListView(vec![
            regex_edn,
            Edn::str("xxabcxx"),
        ])))
        .expect("encode");
        let mut out = CalcitFfiBuffer::empty();
        assert_eq!(
            is_match(req.as_ptr(), req.len(), &mut out),
            buffer_status::OK
        );
        let resp_bytes = slice::from_raw_parts(out.ptr, out.len).to_vec();
        free(out);
        assert_eq!(
            cirru_edn::parse(std::str::from_utf8(&resp_bytes).expect("utf8")).expect("parse"),
            Edn::Bool(true)
        );

        // 4. is-match rejects invalid union member (Number)
        let req = encode_edn(&Edn::List(EdnListView(vec![
            Edn::Number(42.0),
            Edn::str("xxabcxx"),
        ])))
        .expect("encode");
        let mut out = CalcitFfiBuffer::empty();
        assert_eq!(
            is_match(req.as_ptr(), req.len(), &mut out),
            buffer_status::ERROR
        );
        let err_bytes = slice::from_raw_parts(out.ptr, out.len).to_vec();
        free(out);
        let err_msg = String::from_utf8(err_bytes).expect("utf8 error");
        assert!(
            err_msg.contains("did not match any member of union Pattern"),
            "unexpected error: {err_msg}"
        );

        // 5. is-match rejects zero-handle FfiResource token inside Regex
        let mut zero_token = EdnStructView::new(RESOURCE_TOKEN_STRUCT);
        zero_token.insert(RESOURCE_TOKEN_FIELD, Edn::Buffer(vec![0; 16]));
        let mut bad_regex = EdnStructView::new("Regex");
        bad_regex.insert("handle", Edn::Struct(zero_token));
        bad_regex.insert("source", Edn::str("abc"));
        let req = encode_edn(&Edn::List(EdnListView(vec![
            Edn::Struct(bad_regex),
            Edn::str("xxabcxx"),
        ])))
        .expect("encode");
        let mut out = CalcitFfiBuffer::empty();
        assert_eq!(
            is_match(req.as_ptr(), req.len(), &mut out),
            buffer_status::ERROR
        );
        let err_bytes = slice::from_raw_parts(out.ptr, out.len).to_vec();
        free(out);
        let err_msg = String::from_utf8(err_bytes).expect("utf8 error");
        assert!(
            err_msg.contains("non-zero handle and generation"),
            "unexpected error: {err_msg}"
        );
    }
}

fn dynamic_library_name(stem: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{stem}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{stem}.dylib")
    } else {
        format!("lib{stem}.so")
    }
}
