use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

// Symbols from the Swift 6.1.2 Linux toolchain libraries; expected text from `swift-demangle`.

/// `Tf` names a function signature specialization of the function before it. Each letter of the
/// list is one argument, numbered from zero, and `n` (not specialized) prints nothing.
#[test]
fn argument_specializations_decode() {
    assert_eq!(
        dm("_$sSS1poiyS2S_SStFZTf4nnd_n"),
        "function signature specialization <Arg[2] = Dead> of static Swift.String.+ infix(Swift.String, Swift.String) -> Swift.String"
    );
    assert_eq!(
        dm("_$sSS8_copyingyS2SFZTf4nd_n"),
        "function signature specialization <Arg[1] = Dead> of static Swift.String._copying(Swift.String) -> Swift.String"
    );
    assert_eq!(
        dm("_$ss15EmptyCollectionVyxSicisTf4ddn_n"),
        "function signature specialization <Arg[0] = Dead, Arg[1] = Dead> of Swift.EmptyCollection.subscript.setter : (Swift.Int) -> A"
    );
}

/// The letter after the `_` that ends the argument list is the return value's specialization.
#[test]
fn a_return_specialization_decodes() {
    assert_eq!(
        dm("_$sSsySsSnySS5IndexVGcigTf4nn_g"),
        "function signature specialization <Return = Owned To Guaranteed> of Swift.Substring.subscript.getter : (Swift.Range<Swift.String.Index>) -> Swift.Substring"
    );
}

/// An `X` after a specialization letter adds ` and Exploded` to it, and `q` before the kind digit
/// marks the specialization serialized.
#[test]
fn combined_and_serialized_specializations_decode() {
    assert_eq!(
        dm("_$s20_CompilerSwiftParser15SyntaxParseableP01_abD7BuilderE19stringInterpolationxAD0d6StringH0V_tcfC01_abD0010SourceFileD0V_Tg5Tf4gXd_n"),
        "function signature specialization <Arg[0] = Owned To Guaranteed and Exploded, Arg[1] = Dead> of generic specialization <_CompilerSwiftSyntax.SourceFileSyntax> of (extension in _CompilerSwiftSyntaxBuilder):_CompilerSwiftParser.SyntaxParseable.init(stringInterpolation: _CompilerSwiftSyntaxBuilder.SyntaxStringInterpolation) -> A"
    );
    assert_eq!(
        dm(
            "_$s20FoundationNetworking26URLAuthenticationChallengeC15protectionSpace18proposedCredential20previousFailureCount15failureResponse5error6senderAcA013URLProtectionF0C_AA13URLCredentialCSgSiAA11URLResponseCSgs5Error_pSgAA0cD6Sender_ptcfCTfq4nnnnnen_n"
        ),
        "function signature specialization <serialized, Arg[5] = Existential To Protocol Constrained Generic> of FoundationNetworking.URLAuthenticationChallenge.__allocating_init(protectionSpace: FoundationNetworking.URLProtectionSpace, proposedCredential: FoundationNetworking.URLCredential?, previousFailureCount: Swift.Int, failureResponse: FoundationNetworking.URLResponse?, error: Swift.Error?, sender: FoundationNetworking.URLAuthenticationChallengeSender) -> FoundationNetworking.URLAuthenticationChallenge"
    );
}

/// The specialized function can itself be a thunk, a merged symbol or another specialization.
#[test]
fn a_specialization_of_a_thunk_decodes() {
    assert_eq!(
        dm("_$s24CompilerSwiftBasicFormat0cD0C5visity0aB6Syntax05TokenF0VAGF08previousG21WillEndWithWhitespaceL_SbvgTf0snnn_nTm"),
        "merged function signature specialization <Arg[0] = Stack Promoted from Box> of getter of previousTokenWillEndWithWhitespace #1 : Swift.Bool in CompilerSwiftBasicFormat.BasicFormat.visit(CompilerSwiftSyntax.TokenSyntax) -> CompilerSwiftSyntax.TokenSyntax"
    );
    assert_eq!(
        dm(
            "_$s20FoundationEssentials8CalendarV18_weekdayComponents3for2in6anchorSayAA04DateE0VGSgSayAC14RecurrenceRuleV7WeekdayOG_AC9ComponentOAA0I0VtF05firstL0L_SivgTf0snn_nTf4nnx_n"
        ),
        "function signature specialization <Arg[2] = Exploded> of function signature specialization <Arg[0] = Stack Promoted from Box> of getter of firstWeekday #1 : Swift.Int in FoundationEssentials.Calendar._weekdayComponents(for: [FoundationEssentials.Calendar.RecurrenceRule.Weekday], in: FoundationEssentials.Calendar.Component, anchor: FoundationEssentials.Date) -> [FoundationEssentials.DateComponents]?"
    );
    assert_eq!(dm("_$s4main3fooyyFTf4nn_n"), "function signature specialization <> of main.foo() -> ()");
}

/// A local variable's accessor names the accessor before the name, as `swift-demangle` prints it,
/// while a member's accessor stays after the name.
#[test]
fn a_local_variables_accessor_prints_before_its_name() {
    assert_eq!(dm("_$s4main3fooyyF1xL_Sivg"), "getter of x #1 : Swift.Int in main.foo() -> ()");
    assert_eq!(dm("_$s4main1AV1xSivg"), "main.A.x.getter : Swift.Int");
    assert_eq!(dm("_$s4main3fooyyF1xL_SivgTf0n_n"), "function signature specialization <> of getter of x #1 : Swift.Int in main.foo() -> ()");
}

// Symbols of a small library written for these tests, built with Apple Swift 6.4.4.

/// A closure that was built into the function it is given to is named by its symbol, with the types
/// of the values it captured. The names and types are in the order of the letters.
#[test]
fn a_propagated_closure_names_its_symbol_and_what_it_captured() {
    assert_eq!(
        dm("_$s5shelf5twiceyS3i_SStXE_S2iXESitF026$s5shelf4bothyS2i_SStFS2i_E5XEfU_Si0cd1_efG3U0_SiTf1ccn_n"),
        "function signature specialization <Arg[0] = [Closure Propagated : $s5shelf4bothyS2i_SStFS2i_SStXEfU_, Argument Types : [Swift.Int], Arg[1] = [Closure Propagated : $s5shelf4bothyS2i_SStFS2iXEfU0_, Argument Types : [Swift.Int]> of shelf.twice((Swift.Int, Swift.String) -> Swift.Int, (Swift.Int) -> Swift.Int, Swift.Int) -> Swift.Int"
    );
    assert_eq!(
        dm("_$s5shelf5lateryS3ic_SitF33$s5shelf8escapingyS2i_SdtFS2icfU_SiSdTf1En_n"),
        "function signature specialization <Arg[0] = [Escaping Closure Propagated : $s5shelf8escapingyS2i_SdtFS2icfU_, Argument Types : [Swift.IntSwift.Double]> of shelf.later((Swift.Int) -> Swift.Int, Swift.Int) -> Swift.Int"
    );
    assert_eq!(
        dm("_$s4desk4pairyS3iXE_S2iXESitF28$s4desk4sameyS2i_SitFS2icfU_SiTf1EC0n_nTm"),
        "merged function signature specialization <Arg[0] = [Escaping Closure Propagated : $s4desk4sameyS2i_SitFS2icfU_, Argument Types : [Swift.Int], Arg[1] = [Same As Argument 0]> of desk.pair((Swift.Int) -> Swift.Int, (Swift.Int) -> Swift.Int, Swift.Int) -> Swift.Int"
    );
}

/// `p` names the constant that took an argument's place. A struct's fields follow it, without
/// becoming arguments of their own.
#[test]
fn a_propagated_constant_names_its_kind_and_value() {
    assert_eq!(
        dm("_$s5shelf5adderyS2icSi_SdtFS2icfU_SiSdTf3npSi5pSd4612811918334230528_n"),
        "function signature specialization <Arg[1] = [Constant Propagated Struct : Swift.Int][Constant Propagated Integer : 5], Arg[2] = [Constant Propagated Struct : Swift.Double][Constant Propagated Float : 4612811918334230528]> of closure #1 (Swift.Int) -> Swift.Int in shelf.adder(Swift.Int, Swift.Double) -> (Swift.Int) -> Swift.Int"
    );
    assert_eq!(
        dm("_$s4desk4sumsyS2icAA4PairVFS2icfU_ADS2iTf3npSSi3Si4_n"),
        "function signature specialization <Arg[1] = [Constant Propagated Struct : desk.Pair][Constant Propagated Struct : Swift.Int][Constant Propagated Integer : 3][Constant Propagated Struct : Swift.Int][Constant Propagated Integer : 4]> of closure #1 (Swift.Int) -> Swift.Int in desk.sums(desk.Pair) -> (Swift.Int) -> Swift.Int"
    );
    assert_eq!(
        dm("_$s5shelf6readerySiAA4BookVcs7KeyPathCyADSiGFSiADcfU_33_2cada5dd6b81f8f76531a817033706a8ADSiTf3npk_n"),
        "function signature specialization <Arg[1] = [Constant Propagated KeyPath : _2cada5dd6b81f8f76531a817033706a8<shelf.Book,Swift.Int>]> of closure #1 (shelf.Book) -> Swift.Int in shelf.reader(Swift.KeyPath<shelf.Book, Swift.Int>) -> (shelf.Book) -> Swift.Int"
    );
    // Written by hand, like the symbols below. A text gets a `_` in front of a first digit or `_`.
    for (symbol, constant) in [
        ("$s4main3fooyyF3barTf3pg_n", "Global : bar"),
        ("$s4main3fooyyF3barTf3psb_n", "String : u8'bar'"),
        ("$s4main3fooyyF4_123Tf3psw_n", "String : u16'123'"),
        ("$s4main3fooyyF5__barTf3psc_n", "String : objc'_bar'"),
        ("$s4main3fooyyF3a.bTf3psb_n", "String : u8'a.b'"),
    ] {
        assert_eq!(dm(symbol), format!("function signature specialization <Arg[0] = [Constant Propagated {constant}]> of main.foo() -> ()"));
    }
}

/// The function or global that took an argument's place is read like any other symbol, with the
/// ones inside it. A closure's symbol and a text are not.
#[test]
fn a_propagated_function_is_read_too() {
    assert_eq!(
        dm("_$s5shelf3viayS2icS2icFS2icfU_20$s5shelf6tripleyS2iFTf3npf_n"),
        "function signature specialization <Arg[1] = [Constant Propagated Function : shelf.triple(Swift.Int) -> Swift.Int]> of closure #1 (Swift.Int) -> Swift.Int in shelf.via((Swift.Int) -> Swift.Int) -> (Swift.Int) -> Swift.Int"
    );
    assert_eq!(
        dm("$s4main3fooyyF37$s4main3fooyyF14$s4main3bazyyFTf3pg_nTf3pf_n"),
        "function signature specialization <Arg[0] = [Constant Propagated Function : function signature specialization <Arg[0] = [Constant Propagated Global : main.baz() -> ()]> of main.foo() -> ()]> of main.foo() -> ()"
    );
    assert_eq!(
        dm("$s4main3fooyyF14$s4main3bazyyFTf3psb_n"),
        "function signature specialization <Arg[0] = [Constant Propagated String : u8'$s4main3bazyyF']> of main.foo() -> ()"
    );
    assert_eq!(
        dm("$s4main3fooyyF20$s4main1aSivp.cold.1Tf3pg_n.resume.0"),
        "function signature specialization <Arg[0] = [Constant Propagated Global : main.a : Swift.Int with unmangled suffix \".cold.1\"]> of main.foo() -> () with unmangled suffix \".resume.0\""
    );
}

/// Symbols inside a symbol don't get limits of their own: past some depth one is left as it is
/// written, and together they can't expand to more than one symbol may.
#[test]
fn symbols_inside_a_symbol_share_its_limits() {
    let mut nested = "$s4main3bazyyF".to_string();
    while nested.len() < 4000 {
        nested = format!("$s4main3fooyyF{}{nested}Tf3pf_n", nested.len());
    }
    assert!(dm(&nested).contains("[Constant Propagated Function : $s4main3foo"), "the inner ones are left as they are");

    // Each step doubles the text of the type with six more characters.
    let mut ty = "SaySiG".to_string();
    for slot in b'C'..b'M' {
        ty = format!("SDy{ty}A{}G", char::from(slot));
    }
    let long = format!("$s4main1x{ty}vp");
    let repeated = |n: usize| format!("$s4main3fooyyF{}Tf3{}_n", format!("{}{long}", long.len()).repeat(n), "pf".repeat(n));
    assert_eq!(dm(&repeated(2)).matches(&dm(&long)).count(), 2);
    assert_eq!(demangle(&repeated(20)).status, Status::Invalid);
}

/// A missing kind digit, an unknown specialization letter, an `X` after a letter that has no
/// exploded form, a second return letter or a missing `_` are reported invalid, as
/// `swift-demangle` does.
#[test]
fn a_malformed_specialization_is_invalid() {
    for symbol in [
        "_$sSS1poiyS2S_SStFZTf_n",
        "_$sSS1poiyS2S_SStFZTfd_n",
        "_$sSS1poiyS2S_SStFZTf4a_n",
        "_$sSS1poiyS2S_SStFZTf4nX_n",
        "_$sSS1poiyS2S_SStFZTf4gXX_n",
        "_$sSS1poiyS2S_SStFZTf4nd_gg",
        "_$sSS1poiyS2S_SStFZTf11d_n",
        "_$sSS1poiyS2S_SStFZTf4nnd",
        "_$sSS1poiyS2S_SStFZTf4_",
        // Without the closure, a whole type, the number, the symbol, the type or a known kind.
        "$s4main3fooyyFSiTf3cn_n",
        "$s4main3fooyyF3barSidTf1c_n",
        "$s4main3fooyyFTf3nC_n",
        "$s4main3fooyyFTf3pi_n",
        "$s4main3fooyyFSiTf3pf_n",
        "$s4main3fooyyF3barTf3pS_n",
        "$s4main3fooyyF3barTf3pq_n",
        "$s4main3fooyyF3barTf3psq_n",
        // Numbers too large to count anything.
        "$s4main3fooyyF3barTf1cC2147483648_n",
        "$s4main3fooyyFSifU18446744073709551614_",
    ] {
        assert_eq!(demangle(symbol).status, Status::Invalid, "{symbol}");
    }
}

/// The function a specialization is made of prints as `swift-demangle` prints it: a generic
/// signature that spells out no parameter count declares one parameter, so `merge` lists `A`
/// even though its requirements and parameters mention `B` too.
#[test]
fn a_specialized_generic_function_prints_its_signature() {
    assert_eq!(dm("_$s4main3fooyxx_q_tlF"), "main.foo<A>(A, B) -> A");
    assert_eq!(
        dm("_$s22_FoundationCollections17OrderedDictionaryV5merge_16uniquingKeysWithyqd__n_q_q__q_tKXEtKSTRd__x_q_t7ElementRtd__lFTf4gnn_n"),
        "function signature specialization <Arg[0] = Owned To Guaranteed> of _FoundationCollections.OrderedDictionary.merge<A where A1: Swift.Sequence, A1.Element == (A, B)>(_: __owned A1, uniquingKeysWith: (B, B) throws -> B) throws -> ()"
    );
}

/// A number too large to read isn't one that is missing: the repeat count would be taken for 1.
#[test]
fn a_repeat_count_too_large_to_read_is_refused() {
    for mangled in ["$sS2147483648i", "$s1aA2147483648AV"] {
        assert_ne!(demangle(mangled).status, Status::Demangled, "{mangled}");
    }
}
