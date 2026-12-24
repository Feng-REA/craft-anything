use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

#[test]
fn deep_generic_params_decode_as_indexed_names() {
    assert_eq!(
        dm("_$s19ReminderKitInternal7PromiseC4cast2asACyqd__Gqd__m_tlFTq"),
        "method descriptor for ReminderKitInternal.Promise.cast<A>(as: A1.Type) -> ReminderKitInternal.Promise<A1>"
    );
}

#[test]
fn malformed_deep_generic_params_are_invalid() {
    for sym in ["_$s3Foo1bqd_", "_$s3Foo1bqd_d__", "_$s3Foo1bxqd_"] {
        let d = demangle(sym);
        assert_eq!(d.status, Status::Invalid, "{sym}: {:?}", d.demangled);
    }
}

// Own samples built with Apple Swift 6.4.4; the texts are what `swift-demangle` prints for them.
#[test]
fn each_type_a_generic_type_is_nested_in_keeps_its_own_arguments() {
    for (symbol, want) in [
        // The enum around the generic type takes no arguments.
        ("_$s4nest4ShopO5mergeyAC5OrderVy_xGAG_AGtlFZ", "static nest.Shop.merge<A>(nest.Shop.Order<A>, nest.Shop.Order<A>) -> nest.Shop.Order<A>"),
        ("_$s4nest5ShelfV4SlotVySi_SSGWOh", "outlined destroy of nest.Shelf<Swift.Int>.Slot<Swift.String>"),
        // The innermost type takes none.
        ("_$s4nest5ShelfV4SlotV4sideAE4SideOyx_qd___GyF", "nest.Shelf.Slot.side() -> nest.Shelf<A>.Slot<A1>.Side"),
        // Declared in an extension, which takes none either.
        (
            "_$s4nest5ShelfVAASHRzlE5indexyAcASHRzlE5IndexVyx_SSGSSF",
            "(extension in nest):nest.Shelf<A where A: Swift.Hashable>.index(Swift.String) -> (extension in nest):nest.Shelf<A><A where A: Swift.Hashable>.Index<Swift.String>",
        ),
        // `Pebble` conforms to `Weighed` in a third module, so the conformance follows the arguments.
        ("_$s4jars3JarV3LidVy5beach6PebbleV_AH6scales7WeighedAAyHCg_GMa", "type metadata accessor for jars.Jar<beach.Pebble>.Lid"),
    ] {
        assert_eq!(dm(symbol), want);
    }
    // The lists don't count as arguments, of which there may be as many as before.
    assert_eq!(dm("$s4main3FooV3BarV1CVyS64i__GMa"), format!("type metadata accessor for main.Foo<{}>.Bar.C", ["Swift.Int"; 64].join(", ")));
    // The outermost of many nested types can be the one with an argument.
    let deep = format!("$s4main{}ySi{}GMa", "1AV".repeat(100), "_".repeat(99));
    assert_eq!(dm(&deep), format!("type metadata accessor for main.A<Swift.Int>{}", ".A".repeat(99)));
    // More lists of arguments than types, a metadata symbol as an argument, and arguments of a protocol
    // (`swift-demangle` prints these another way).
    for symbol in ["_$s4nest5ShelfVyx_GMa", "_$s4nest5ShelfVyx_SiGMa", "$s4nest5ShelfV4SlotVySiMa_SSGMa", "$s4nest5ShelfV4SlotPySi_SSGMa"] {
        let d = demangle(symbol);
        assert_eq!(d.status, Status::Invalid, "{symbol}: {:?}", d.demangled);
    }
}
