use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

/// The function type with these letters, for the types before it.
fn lowered(types: &str, letters: &str) -> String {
    dm(&format!("$s{types}I{letters}_D"))
}

// Our own library `parcels`, built with Apple Swift 6.4.4; the texts are what `swift-demangle` prints.
#[test]
fn a_thunk_names_both_forms_of_the_function_it_converts() {
    for (symbol, want) in [
        (
            "_$sSbIegy_10ObjectiveC8ObjCBoolVIeyBy_TR",
            "reabstraction thunk helper from @escaping @callee_guaranteed (@unowned Swift.Bool) -> () \
             to @escaping @callee_unowned @convention(block) (@unowned ObjectiveC.ObjCBool) -> ()",
        ),
        (
            "_$s7parcels6ParcelVSSSis5Error_pIegggdzo_ACSSSisAD_pIegnnrzo_TRTA",
            "partial apply forwarder for reabstraction thunk helper \
             from @escaping @callee_guaranteed (@guaranteed parcels.Parcel, @guaranteed Swift.String) -> (@unowned Swift.Int, @error @owned Swift.Error) \
             to @escaping @callee_guaranteed (@in_guaranteed parcels.Parcel, @in_guaranteed Swift.String) -> (@out Swift.Int, @error @owned Swift.Error)",
        ),
        (
            "_$sxSbIeghnd_xSbIeghnr_s8SendableRzlTR",
            "reabstraction thunk helper <A where A: Swift.Sendable> from @escaping @callee_guaranteed @Sendable (@in_guaranteed A) -> (@unowned Swift.Bool) \
             to @escaping @callee_guaranteed @Sendable (@in_guaranteed A) -> (@out Swift.Bool)",
        ),
        (
            "_$sIeAghH_ytIeAghHr_TRTu",
            "async function pointer to reabstraction thunk helper from @escaping @isolated(any) @callee_guaranteed @Sendable @async () -> () \
             to @escaping @isolated(any) @callee_guaranteed @Sendable @async () -> (@out ())",
        ),
        // An older letter for the same thunk, made up.
        ("$sIeg_IeyB_Tr", "reabstraction thunk from @escaping @callee_guaranteed () -> () to @escaping @callee_unowned @convention(block) () -> ()"),
    ] {
        assert_eq!(dm(symbol), want);
    }
}

#[test]
fn a_completion_handler_block_names_its_function_type_and_result() {
    let block = "@escaping @callee_unowned @convention(block)";
    assert_eq!(
        dm("_$sSo7NSArrayCIeyBhy_SaySo16NSURLSessionTaskCGTz_"),
        format!("@objc completion handler block implementation for {block} @Sendable (@unowned __C.NSArray) -> () with result type [__C.NSURLSessionTask]")
    );
    assert_eq!(dm("_$sIeyBh_ytTZ_"), format!("checked @objc completion handler block implementation for {block} @Sendable () -> () with result type ()"));
    // Made up: a flag that says an error came, and a generic block.
    assert_eq!(dm("$sIeyB_ytTz0_"), format!("@objc completion handler block implementation for {block} () -> () with result type () nonzero on error"));
    assert_eq!(dm("$sIeyB_ytTz1_"), format!("@objc completion handler block implementation for {block} () -> () with result type () zero on error"));
    assert_eq!(
        dm("$sxIeyBy_xSHRzlTz_"),
        format!("@objc completion handler block implementation for <A where A: Swift.Hashable>{block} (@unowned A) -> () with result type A")
    );
}

#[test]
fn an_optional_lowered_function_is_in_parentheses() {
    assert_eq!(dm("_$sSSIegg_SgWOe"), "outlined consume of (@escaping @callee_guaranteed (@guaranteed Swift.String) -> ())?");
    assert_eq!(dm("$sIeg_XMTD"), "@thick (@escaping @callee_guaranteed () -> ()).Type");
    // So is one of any kind before `.Type`, which would read as what it returns.
    assert_eq!(dm("$sIeg_mD"), "(@escaping @callee_guaranteed () -> ()).Type");
    assert_eq!(dm("$sS2icmD"), "((Swift.Int) -> Swift.Int).Type");
}

/// Every letter in a type made up for it. The words are Apple's.
#[test]
fn each_letter_of_a_lowered_function_type_has_its_word() {
    for (letters, words) in [
        ("g", "@callee_guaranteed"),
        ("ey", "@escaping @callee_unowned"),
        ("ex", "@escaping @callee_owned"),
        ("et", "@escaping @convention(thin)"),
        ("eAg", "@escaping @isolated(any) @callee_guaranteed"),
        ("eNg", "@escaping @caller_isolated @callee_guaranteed"),
        ("eANg", "@escaping @isolated(any) @caller_isolated @callee_guaranteed"),
        ("dg", "@differentiable @callee_guaranteed"),
        ("lg", "@differentiable(_linear) @callee_guaranteed"),
        ("fg", "@differentiable(_forward) @callee_guaranteed"),
        ("rg", "@differentiable(reverse) @callee_guaranteed"),
        ("gB", "@callee_guaranteed @convention(block)"),
        ("gC", "@callee_guaranteed @convention(c)"),
        ("gM", "@callee_guaranteed @convention(method)"),
        ("gO", "@callee_guaranteed @convention(objc_method)"),
        ("gK", "@callee_guaranteed @convention(closure)"),
        ("gW", "@callee_guaranteed @convention(witness_method)"),
        ("gA", "@callee_guaranteed @yield_once"),
        ("gI", "@callee_guaranteed @yield_once_2"),
        ("gG", "@callee_guaranteed @yield_many"),
        ("gMAhH", "@callee_guaranteed @convention(method) @yield_once @Sendable @async"),
    ] {
        assert_eq!(lowered("", letters), format!("{words} () -> ()"));
    }
    for (letter, words) in [
        ("i", "@in"),
        ("c", "@in_constant"),
        ("l", "@inout"),
        ("b", "@inout_aliasable"),
        ("n", "@in_guaranteed"),
        ("X", "@in_cxx"),
        ("x", "@owned"),
        ("y", "@unowned"),
        ("g", "@guaranteed"),
        ("e", "@deallocating"),
        ("v", "@pack_owned"),
        ("p", "@pack_guaranteed"),
        ("m", "@pack_inout"),
        ("yw", "@unowned @noDerivative"),
        ("yT", "@unowned sending"),
        ("yI", "@unowned isolated"),
        ("yL", "@unowned sil_implicit_leading_param"),
        ("ywT", "@unowned @noDerivative sending"),
        // Two of the last three marks, as in every `nonisolated(nonsending)` closure: Apple prints neither.
        ("yIL", "@unowned"),
    ] {
        assert_eq!(lowered("Si", &format!("g{letter}")), format!("@callee_guaranteed ({words} Swift.Int) -> ()"));
    }
    for (letter, words) in [
        ("r", "@out"),
        ("o", "@owned"),
        ("d", "@unowned"),
        ("u", "@unowned_inner_pointer"),
        ("a", "@autoreleased"),
        ("k", "@pack_out"),
        ("ow", "@owned @noDerivative"),
        // `l`, `g` and `m` are results after one of the letters above and in an error, and parameters before.
        ("zl", "@error @guaranteed_address"),
        ("zg", "@error @guaranteed"),
        ("zm", "@error @inout"),
        ("Yl", "@yields @inout"),
    ] {
        assert_eq!(lowered("Si", &format!("g{letter}")), format!("@callee_guaranteed () -> ({words} Swift.Int)"));
    }
    assert_eq!(
        lowered("SiSbSSs5Error_p", "gTyoYlzo"),
        "@callee_guaranteed (@unowned Swift.Int) -> sending (@owned Swift.Bool, @yields @inout Swift.String, @error @owned Swift.Error)"
    );
}

#[test]
fn a_generic_lowered_function_names_its_signature_and_the_types_it_is_used_with() {
    assert_eq!(lowered("xl", "egr"), "@escaping @callee_guaranteed <A> () -> (@out A)");
    assert_eq!(
        lowered("xxSHRzlySi", "segnr"),
        "@escaping @callee_guaranteed @substituted <A where A: Swift.Hashable> (@in_guaranteed A) -> (@out A) for <Swift.Int>"
    );
    // Its own signature, and the one of the form it is used with.
    assert_eq!(
        lowered("xxSQRzlSHRzlySi", "segnr"),
        "@escaping @callee_guaranteed <A where A: Swift.Equatable> @substituted <A where A: Swift.Hashable> (@in_guaranteed A) -> (@out A) for <Swift.Int>"
    );
}

#[test]
fn a_lowered_function_type_without_its_parts_is_invalid() {
    for symbol in [
        "$sIe_D",             // not how it is called
        "$sIegh",             // no end
        "$sSiIegq_D",         // no such letter
        "$sIegy_D",           // a parameter without its type
        "$sSiIeg_D",          // a type without its letter
        "$s4main1fyyFIegy_D", // a function in place of a type
        "$sSidIegy_D",        // the type of a variadic parameter, outside a tuple
        "$sSiSSIegoy_D",      // a parameter after a result
        "$sSiIegyTw_D",       // marks in the wrong order
        "$sSiIegY_D",         // a yield that isn't said to be passed in any way
        "$sSiIegz_D",         // an error likewise
        "$sxxySiIsegnr_D",    // used with a type but not generic
        "$sxxlSiIsegnr_D",    // no list of the types it is used with
        "$sIeg_TR",           // one form
        "$sIeyBh_Tz_",        // no result
        "$sIeyBh_ytTz",       // no index
        "$sIeyBh_ytTz2_",     // no such flag
    ] {
        let d = demangle(symbol);
        assert_eq!(d.status, Status::Invalid, "{symbol}: {:?}", d.demangled);
    }
}

/// A short symbol can ask for a very long text. Each type of the first one holds the one before it
/// twice, the second passes a long name 257 times, the third is a tuple of 513 long types, and the
/// fourth has two signatures with a long name 128 times in each.
#[test]
fn a_lowered_function_type_that_expands_too_much_is_invalid() {
    let doubling: String = ('A'..='N').map(|before| format!("SayA2{before}Iegyy_G")).collect();
    let passed = format!("4main1000{}VA64CA64CA64CA64CIeg{}_D", "a".repeat(1000), "y".repeat(257));
    let tuple = format!("Say{}Ieg{}_G_{}t", "Si".repeat(100), "y".repeat(100), "A64A".repeat(8));
    let long = format!("4main1000{}V_A64CA64CtRszl", "a".repeat(1000));
    let signatures = format!("{long}AC_A64CA64CtRszlySiIsg_D");
    for code in [format!("SayIeg_G{doubling}"), passed, tuple, signatures] {
        assert_eq!(demangle(&format!("$s{code}")).reason.as_deref(), Some("symbol expands too much"), "{code}");
    }
}
