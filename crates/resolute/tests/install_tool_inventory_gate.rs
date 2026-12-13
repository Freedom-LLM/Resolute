#[test]
fn the_dependency_free_tool_inventory_names_the_implemented_offer_tool() {
    let guide=std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/install.md")).unwrap();
    let paragraph=guide.split("## Optional dependencies").nth(1).unwrap().split("This list is the tools").next().unwrap();
    assert!(paragraph.contains("Read") && paragraph.contains("Write"));
    assert!(resolute::tools::exec::is_implemented("Offer"));
    assert!(paragraph.split(|ch:char|!ch.is_ascii_alphanumeric()).any(|word|word=="Offer"),"The install guide omits the dependency-free Offer tool");
}
