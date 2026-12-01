use calcit_bindgen::{InterfaceContract, load_contract, validate_external_wit};
use std::fs;

#[test]
fn external_record_layout_is_checked_before_embedding() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("world.wit");
    let wit = "package external:example;
        interface host {
            record nums { %f32: f32, %f64: f64, i16: s16, i32: s32, i64: s64, i8: s8,
                          %u16: u16, %u32: u32, %u64: u64, %u8: u8 }
            numeric-scalars: func(input: nums) -> nums;
        }
        world demo {
            import host;
            use host.{nums};
            export call-host-numeric-scalars: func(input: nums) -> nums;
            export echo-numeric-scalars: func(input: nums) -> nums;
        }";
    let InterfaceContract::Component(mut document) =
        load_contract("tests/fixtures/component-interface.cirru").unwrap()
    else {
        panic!("expected component")
    };
    document
        .definitions
        .retain(|f| f.name.ends_with("numeric-scalars"));
    for binding in &mut document.definitions {
        if binding.module.is_some() {
            binding.module = Some("external:example/host".into());
        }
    }
    let check = |world: &str| {
        fs::write(&path, world).unwrap();
        validate_external_wit(&document, &path)
    };
    check(wit).unwrap();
    let reordered = check(&wit.replace("i16: s16, i32: s32", "i32: s32, i16: s16")).unwrap_err();
    assert!(
        reordered.contains("record field 2: Calcit uses 'i16', external WIT uses 'i32'"),
        "{reordered}"
    );
    let signed = check(&wit.replace("%u64: u64", "%u64: s64")).unwrap_err();
    assert!(signed.contains("field u64"), "{signed}");
}
