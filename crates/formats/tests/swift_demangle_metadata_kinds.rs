use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

fn invalid(symbol: &str) {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Invalid, "{symbol} should be invalid, got {:?}", d.demangled);
}

// Symbols from macOS 15.7 and Xcode 26.0 beta system binaries, expected text from `swift-demangle`.
// Symbols starting `$s1x`, `$s4main` or `$s5shelf` (Swift 6.4) were built with `swiftc` or written by
// hand and checked with `swift-demangle`.

/// `MK` follows a protocol conformance descriptor and prints it after a short prefix.
#[test]
fn a_metadata_cache_of_a_conformance_descriptor_decodes() {
    assert_eq!(dm("_$s7Testing3TagVSeAAMcMK"), "metadata instantiation cache for protocol conformance descriptor for Testing.Tag : Swift.Decodable in Testing");
    assert_eq!(
        dm("_$sSo10SGDataTypeVSQSCMcMK"),
        "metadata instantiation cache for protocol conformance descriptor for __C.SGDataType : Swift.Equatable in __C_Synthesized"
    );
    assert_eq!(dm("$s1x6SquareVSHAAMcMK"), "metadata instantiation cache for protocol conformance descriptor for x.Square : Swift.Hashable in x");
    // The operand can be any other symbol that is not a marker: another global, or a module.
    assert_eq!(dm("$s4main1SVMnMK"), "metadata instantiation cache for nominal type descriptor for main.S");
    assert_eq!(dm("$s4mainMK"), "metadata instantiation cache for main");
}

/// `MD` is the cache a type's metadata is demangled into; the type is a whole type.
#[test]
fn a_demangling_cache_variable_decodes() {
    assert_eq!(dm("_$sSS_SitMD"), "demangling cache variable for type metadata for (Swift.String, Swift.Int)");
    assert_eq!(dm("_$sShySiGMD"), "demangling cache variable for type metadata for Swift.Set<Swift.Int>");
    assert_eq!(dm("_$sSi3loc_SS4texttMD"), "demangling cache variable for type metadata for (loc: Swift.Int, text: Swift.String)");
    assert_eq!(dm("_$sSo8NSScreenCSgMD"), "demangling cache variable for type metadata for __C.NSScreen?");
    assert_eq!(dm("_$sSo5NSURLCmMD"), "demangling cache variable for type metadata for __C.NSURL.Type");
    assert_eq!(dm("$s1x6HolderCyAA6SquareVGMD"), "demangling cache variable for type metadata for x.Holder<x.Square>");
    assert_eq!(dm("$s1x4KindO_AA3BoxVySdGtMD"), "demangling cache variable for type metadata for (x.Kind, x.Box<Swift.Double>)");
}

/// Swift 6.4 writes `Md` and `MR` where older compilers wrote `MD`. `Mb` and `MM` come with a generic
/// type specialized ahead of time, and `Mg`, `Mh` and `Mk` with a replaceable opaque result type.
#[test]
fn the_kinds_newer_compilers_write_decode() {
    let pair = "_$s5shelf4PairVySiSDySSAA4BookVGG";
    assert_eq!(dm(&format!("{pair}Md")), "demangling cache variable for type metadata for shelf.Pair<Swift.Int, [Swift.String : shelf.Book]>");
    assert_eq!(dm(&format!("{pair}MR")), "mangled name ref for type metadata for shelf.Pair<Swift.Int, [Swift.String : shelf.Book]>");
    assert_eq!(dm("_$s5shelf3BoxCySiGMb"), "canonical specialized generic type metadata accessor for shelf.Box<Swift.Int>");
    assert_eq!(dm("_$s5shelf3BoxCySiGMM"), "specialized generic metaclass for shelf.Box<Swift.Int>");
    assert_eq!(dm("_$s5shelf4someQryFQOMg"), "opaque type descriptor accessor for <<opaque return type of shelf.some() -> some>>");
    assert_eq!(dm("_$s5shelf4someQryFQOMh"), "opaque type descriptor accessor impl for <<opaque return type of shelf.some() -> some>>");
    assert_eq!(dm("_$s5shelf4someQryFQOMk"), "opaque type descriptor accessor var for <<opaque return type of shelf.some() -> some>>");
}

/// `MXM`, `MXE` and `MXX` describe what a type is declared in: its module, an extension, or a
/// function or private declaration.
#[test]
fn context_descriptors_decode() {
    assert_eq!(dm("_$s5shelfMXM"), "module descriptor shelf");
    assert_eq!(dm("_$s5shelf3BoxCAASiRszlEMXE"), "extension descriptor (extension in shelf):shelf.Box<A where A == Swift.Int>");
    assert_eq!(dm("_$s5shelf5localypyFMXX"), "anonymous descriptor shelf.local() -> Any");
    assert_eq!(dm("_$s5shelf5localypyF5InnerL_VMXX"), "anonymous descriptor Inner #1 in shelf.local() -> Any");
    assert_eq!(dm("$s4main1SV4Side33_0123456789ABCDEF0123456789ABCDEFLLOMXX"), "anonymous descriptor main.S.(Side in _0123456789ABCDEF0123456789ABCDEF)");
    assert_eq!(dm("$s4main1fQryFQOMXX"), "anonymous descriptor <<opaque return type of main.f() -> some>>");
    assert_eq!(dm("$s4main1xQrvpQOMXE"), "extension descriptor <<opaque return type of main.x : some>>");

    invalid("$s4main1SVMXM"); // a type is not a module
    invalid("$s4main1SVMnMXE"); // nor a descriptor a place to declare something in
    invalid("$s4main3FooVySiGMXX"); // nor a type with its arguments
    invalid("$s1XL_MXM"); // nor the name of a local declaration without its type
    invalid("$s4main1SVMX");
}

/// `MF` and `MB` name a type with no word such as `for` in front of it.
#[test]
fn field_and_builtin_descriptors_decode() {
    assert_eq!(dm("_$ss5SIMD4VMF"), "reflection metadata field descriptor Swift.SIMD4");
    assert_eq!(dm("_$sSj_pMF"), "reflection metadata field descriptor Swift.Numeric");
    assert_eq!(dm("_$ss8_PtrAuthO3KeyVMF"), "reflection metadata field descriptor Swift._PtrAuth.Key");
    assert_eq!(dm("$s1x5Shape_pMF"), "reflection metadata field descriptor x.Shape");
    assert_eq!(dm("_$sBBMB"), "reflection metadata builtin descriptor Builtin.UnsafeValueBuffer");
    assert_eq!(dm("_$sSo6CGSizeVMB"), "reflection metadata builtin descriptor __C.CGSize");
    assert_eq!(dm("_$s12DebuggerLLDB20SessionProgressEventC5ErrorOMB"), "reflection metadata builtin descriptor DebuggerLLDB.SessionProgressEvent.Error");
}

/// `MP` is the pattern the runtime builds a generic type's metadata from.
#[test]
fn a_generic_metadata_pattern_decodes() {
    assert_eq!(dm("_$ss13AnyCollectionVMP"), "generic type metadata pattern for Swift.AnyCollection");
    assert_eq!(dm("_$ss12Zip2SequenceV8IteratorVMP"), "generic type metadata pattern for Swift.Zip2Sequence.Iterator");
    assert_eq!(
        dm("_$s6XCTest3Box33_8A3DF7466C50553FA6980E49458734D6LLCMP"),
        "generic type metadata pattern for XCTest.(Box in _8A3DF7466C50553FA6980E49458734D6)"
    );
}

/// `MA` names a type, a protocol and a module, as a conformance descriptor does.
#[test]
fn an_associated_type_descriptor_decodes() {
    assert_eq!(dm("_$sSSSKsMA"), "reflection metadata associated type descriptor Swift.String : Swift.BidirectionalCollection in Swift");
    assert_eq!(dm("_$sSDyxq_GSlsMA"), "reflection metadata associated type descriptor [A : B] : Swift.Collection in Swift");
    assert_eq!(dm("_$s3AST9TypeArrayVSlAAMA"), "reflection metadata associated type descriptor AST.TypeArray : Swift.Collection in AST");
    assert_eq!(dm("_$sSo10NLLanguageaSYSCMA"), "reflection metadata associated type descriptor __C.NLLanguage : Swift.RawRepresentable in __C_Synthesized");
    assert_eq!(dm("$s1x3BoxVyxGAA5ShapeAAMA"), "reflection metadata associated type descriptor x.Box<A> : x.Shape in x");
}

/// `MU`, `Ms` and `Mt` are the Objective-C interop pieces of a Swift class.
#[test]
fn objc_class_descriptors_decode() {
    assert_eq!(dm("_$s6IDEKit12ActivityViewCMU"), "ObjC metadata update function for IDEKit.ActivityView");
    assert_eq!(dm("_$s8DeltaKit22DiscardChangesMenuItemCMs"), "ObjC resilient class stub for DeltaKit.DiscardChangesMenuItem");
    assert_eq!(dm("_$s8DeltaKit22DiscardChangesMenuItemCMt"), "full ObjC resilient class stub for DeltaKit.DiscardChangesMenuItem");
    assert_eq!(
        dm("_$s14InstrumentsKit17ActionPopoverItem33_34B2968A1CE000BE7DAA892A48C2D125LLCMt"),
        "full ObjC resilient class stub for InstrumentsKit.(ActionPopoverItem in _34B2968A1CE000BE7DAA892A48C2D125)"
    );
}

/// `swift-demangle` prints `(extension in Foundation):` before the name of a type declared in an
/// extension, which this demangler leaves out by design.
#[test]
fn a_type_declared_in_an_extension_leaves_out_the_extension_prefix() {
    assert_eq!(
        dm("_$s10Foundation4DataV13MachObjectLibE13ScanningErrorOMB"),
        "reflection metadata builtin descriptor (extension in MachObjectLib):Foundation.Data.ScanningError"
    );
    assert_eq!(
        dm("_$s10Foundation17AsyncLineSequenceVySo12NSURLSessionCAAE0B5BytesVGMD"),
        "demangling cache variable for type metadata for Foundation.AsyncLineSequence<(extension in Foundation):__C.NSURLSession.AsyncBytes>"
    );
    assert_eq!(
        dm("_$s10Foundation15AttributeScopesO14XCUIAutomationE28SyntaxHighlightingAttributesVMF"),
        "reflection metadata field descriptor (extension in XCUIAutomation):Foundation.AttributeScopes.SyntaxHighlightingAttributes"
    );
}

/// A kind that describes one type refuses a module, a function, a conformance, another global or
/// a bare name, as `swift-demangle` does.
#[test]
fn a_type_kind_after_something_that_is_not_a_type_is_invalid() {
    for kind in ["MD", "Md", "MR", "Mb", "MM", "MF", "MP", "MB", "MU", "Mt", "Ms"] {
        invalid(&format!("$s4main{kind}"));
        invalid(&format!("$s4main1fyyF{kind}"));
        invalid(&format!("$s4main1SVMa{kind}"));
        invalid(&format!("$s4main1SVMn{kind}"));
        invalid(&format!("$s4main1SVSQAAMc{kind}"));
        invalid(&format!("$s4main1SV4mainE{kind}"));
        invalid(&format!("$s4main1SV1x{kind}"));
        invalid(&format!("$s4main1fQryFQO{kind}"));
        invalid(&format!("$sSid{kind}"));
        invalid(&format!("$s{kind}"));
    }
}

/// `MA` needs a type, a protocol and a module, in that order; a missing part, a function or another
/// global as the type, or something that is not a module in the last place is refused.
#[test]
fn an_associated_type_descriptor_needs_a_type_a_protocol_and_a_module() {
    invalid("$s4main1SVMA");
    invalid("$s4main1SVSQMA");
    invalid("$s4mainSQAAMA");
    invalid("$s4main1fyyFSQAAMA");
    invalid("$s4main1SVMaSQAAMA");
    invalid("$s4main1SVSQAAMcMA");
    invalid("$sSiSgSQAAMA");
    invalid("$sMA");
}

/// `MK` takes one thing; with nothing before it, or only a marker, there is nothing to cache.
#[test]
fn a_metadata_cache_needs_something_to_cache() {
    invalid("$sMK");
    invalid("$s4main1SVMKMD");
}
