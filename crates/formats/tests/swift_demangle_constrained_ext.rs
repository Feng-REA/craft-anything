use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

#[test]
fn constrained_extension_r_form_has_no_leading_parameters() {
    assert_eq!(dm("_$sSDsSHR_rlE"), "(extension in Swift):Swift.Dictionary< where B: Swift.Hashable>");
}

#[test]
fn unconstrained_extension_l_form_lists_introduced_parameters() {
    assert_eq!(dm("_$sSDsSHR_lE"), "(extension in Swift):Swift.Dictionary<A where B: Swift.Hashable>");
}

#[test]
fn constrained_extension_needs_a_requirement() {
    let d = demangle("_$sSDsSHrlE");
    assert_eq!(d.status, Status::Invalid);
}

#[test]
fn constrained_extension_rejects_second_r_operator() {
    let d = demangle("_$sSDsSHR_rrlE");
    assert_eq!(d.status, Status::Invalid);
}

#[test]
fn constrained_signature_needs_its_terminator() {
    let d = demangle("_$sSHRzr");
    assert_eq!(d.status, Status::Invalid);
}

/// Between `r` and `l` come the numbers of generic parameters, one for each depth. The symbols in
/// `shapes` are from a small library of our own built with Swift 6.4, which also uses
/// `Collection.map`; the ones in `main` were written by hand. Expected text from `swift-demangle`.
#[test]
fn a_signature_names_as_many_parameters_as_it_declares() {
    assert_eq!(dm("_$s6shapes6zipAllyx_q_q0_tx_q_q0_tr1_lF"), "shapes.zipAll<A, B, C>(A, B, C) -> (A, B, C)");
    assert_eq!(
        dm("_$s6shapes8matchingySbx_q_tAA5ShapeRzAaCR_4EdgeQy_ADRtzr0_lF"),
        "shapes.matching<A, B where A: shapes.Shape, B: shapes.Shape, A.Edge == B.Edge>(A, B) -> Swift.Bool"
    );
    assert_eq!(
        dm("_$sSlsE3mapySayqd__Gqd__7ElementQzqd_0_YKXEqd_0_YKs5ErrorRd_0_r0_lF"),
        "(extension in Swift):Swift.Collection.map<A, B where B1: Swift.Error>((A.Element) throws(B1) -> A1) throws(B1) -> [A1]"
    );
    assert_eq!(dm("$s4main4PairVAASQRzSQR_r0_lE1gyyF"), "(extension in main):main.Pair<A, B where A: Swift.Equatable, B: Swift.Equatable>.g() -> ()");
    assert_eq!(
        dm("$s4main4PairVyxq_GSQAASQRzSQR_r0_lMc"),
        "protocol conformance descriptor for <A, B where A: Swift.Equatable, B: Swift.Equatable> main.Pair<A, B> : Swift.Equatable in main"
    );

    // Each depth has a list of its own, and `z` is an empty one.
    assert_eq!(dm("$s4main4PairV1fyyqd__AA1PRd__r0__lF"), "main.Pair.f<A, B><A1 where A1: main.P>(A1) -> ()");
    assert_eq!(dm("$s4main1fyyxrz_lF"), "main.f<><A1>(A) -> ()");
    // A type that isn't a function has a space before it.
    assert_eq!(dm("$sxq_cr0_lu"), "<A, B>(B) -> A");
    assert_eq!(dm("$sxq_cSgr0_lu"), "<A, B> ((B) -> A)?");
    // `swift-demangle` names the first 128 parameters of a depth.
    assert!(dm("$s4main1fyyxr126_lF").ends_with(", WE, XE>(A) -> ()"));
    assert!(dm("$s4main1fyyxr999_lF").ends_with(", WE, XE, ...>(A) -> ()"));

    for symbol in ["$s4main1fyyxr0_F", "$s4main1fyyxr0lF", "$s4main1fyyxr0_xlF", "$s4main1fyyxr0_l0_lF", "$s4main1fyyxr2147483648_lF"] {
        assert_eq!(demangle(symbol).status, Status::Invalid, "{symbol}");
    }
}
