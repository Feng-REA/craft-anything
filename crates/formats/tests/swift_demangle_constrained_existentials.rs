use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

// Our own library `crates`, built with Apple Swift 6.4.4; the texts are what `swift-demangle` prints.
#[test]
fn a_constrained_existential_says_what_its_associated_types_are() {
    for (symbol, want) in [
        ("_$s6crates4keptAA5Crate_pSi4ItemAaCPRts_XPvp", "crates.kept : any crates.Crate<Self.crates.Crate.Item == Swift.Int>"),
        (
            "_$s6crates7swapAllyyAA4Pair_pSi4LeftAaCPRts_SS5RightAERtsXPF",
            "crates.swapAll(any crates.Pair<Self.crates.Pair.Left == Swift.Int, Self.crates.Pair.Right == Swift.String>) -> ()",
        ),
        (
            "_$s6crates5labelySSAA5Crate_AA5NamedpSi4ItemAaCPRts_XPF",
            "crates.label(any crates.Crate & crates.Named<Self.crates.Crate.Item == Swift.Int>) -> Swift.String",
        ),
        (
            "_$s6crates4nestyypAA5Crate_pAaC_pSi4ItemAaCPRts_XPAFRS_XPF",
            "crates.nest(any crates.Crate<Self.crates.Crate.Item == any crates.Crate<Self.crates.Crate.Item == Swift.Int>>) -> Any",
        ),
        (
            "_$s6crates4wrapySayAA5Crate_px4ItemRts_XPGx_AaC_pxAERS_XPtlF",
            "crates.wrap<A>(A, any crates.Crate<Self.Item == A>) -> [any crates.Crate<Self.Item == A>]",
        ),
        ("_$s6crates4makeAA5Crate_pSi4ItemAaCPRts_XPSgyF", "crates.make() -> (any crates.Crate<Self.crates.Crate.Item == Swift.Int>)?"),
        ("_$s6crates4kindyypAA5Crate_pSi4ItemAaCPRts_XPXpF", "crates.kind(any crates.Crate<Self.crates.Crate.Item == Swift.Int>.Type) -> Any"),
        ("_$s6crates6kindOfyypAA5Crate_pSi4ItemAaCPRts_XPmF", "crates.kindOf((any crates.Crate<Self.crates.Crate.Item == Swift.Int>).Type) -> Any"),
    ] {
        assert_eq!(dm(symbol), want);
    }
}

/// Without them it would read as a function that returns a type.
#[test]
fn the_type_of_a_function_is_in_parentheses() {
    assert_eq!(dm("$s4main1fyyS2icmF"), "main.f(((Swift.Int) -> Swift.Int).Type) -> ()");
    assert_eq!(dm("$sS2iXCmD"), "(@convention(c) (Swift.Int) -> Swift.Int).Type");
    assert_eq!(dm("$sS2icSgmD"), "((Swift.Int) -> Swift.Int)?.Type");
}

/// No requirement, none or two marked as the first, one without a name or a type, a metadata symbol in
/// place of the type, and a type that isn't an existential (which `swift-demangle` takes).
#[test]
fn a_constrained_existential_without_its_parts_is_invalid() {
    for symbol in [
        "$s4main1xAA1P_pXPvp",
        "$s4main1xAA1P_pSi1TRtsXPvp",
        "$s4main1xAA1P_pSi1TRts_SS1URts_XPvp",
        "$s4main1xAA1P_pSiRts_XPvp",
        "$s4main1xAA1P_p1TRts_XPvp",
        "$s4main1xAA1P_pSiMa1TRts_XPvp",
        "$s4main1xSiSi1TRts_XPvp",
    ] {
        assert_eq!(demangle(symbol).status, Status::Invalid, "{symbol}");
    }
}

/// Each layer writes the one before it twice, the second time as a substitution of a few bytes.
#[test]
fn nested_constrained_existentials_that_expand_too_much_are_invalid() {
    let layers = |slots: &[&str]| {
        let inner = slots.iter().fold("ypSi1TRts_XPSg".to_string(), |inner, slot| format!("yp{inner}_{slot}t1TRts_XPSg"));
        demangle(&format!("$s4main1x{inner}vp"))
    };
    let slots = ["AE", "AH", "AK", "AN", "AQ", "AT", "AW", "AZ", "A1_", "A4_", "A7_", "A10_", "A13_", "A16_"];
    let two = layers(&slots[..2]).demangled.unwrap_or_default();
    assert_eq!(two.matches("Swift.Int").count(), 4, "{two}");
    let many = layers(&slots);
    assert_eq!(many.reason.as_deref(), Some("symbol expands too much"), "{:?}", many.status);
}
