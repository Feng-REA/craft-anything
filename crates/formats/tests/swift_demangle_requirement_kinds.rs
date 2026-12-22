use craft_anything_formats::swift_demangle::{Status, demangle};

fn dm(symbol: &str) -> String {
    let d = demangle(symbol);
    assert_eq!(d.status, Status::Demangled, "{symbol}: {:?}", d.reason);
    d.demangled.unwrap_or_default()
}

/// `main.f` with one parameter and the requirement `code`, as `swift-demangle` prints it.
fn requirement(code: &str) -> String {
    let text = dm(&format!("$s4main1fyyx{code}lF"));
    let inner = text.strip_prefix("main.f<A where ").and_then(|t| t.strip_suffix(">(A) -> ()"));
    inner.unwrap_or_else(|| panic!("{code}: {text}")).to_string()
}

// Our own library `limits`, built with Apple Swift 6.4.4; the texts are what `swift-demangle` prints.
#[test]
fn a_type_can_have_to_be_a_class_or_a_reference_or_need_not_be_copied() {
    for (symbol, want) in [
        ("_$s6limits6repairyyxAA7VehicleCRbzlF", "limits.repair<A where A: limits.Vehicle>(A) -> ()"),
        ("_$s6limits5shareyyxRlzClF", "limits.share<A where A: AnyObject>(A) -> ()"),
        ("_$s6limits4holdyyxRi_zRi0_zlF", "limits.hold<A where A: ~Swift.Copyable, A: ~Swift.Escapable>(A) -> ()"),
        ("_$s6limits4parkyyxAA6GarageRzAA7VehicleC3CarRczlF", "limits.park<A where A: limits.Garage, A.Car: limits.Vehicle>(A) -> ()"),
        ("_$s6limits4lendyyxAA6GarageRz5SpareRmzClF", "limits.lend<A where A: limits.Garage, A.Spare: AnyObject>(A) -> ()"),
        // The type a requirement is about can stand before it, as one that was named already does.
        (
            "_$s6limits6polishyyxAA6GarageRzAA7VehicleC3CarRczAA6TaggedAGRQAF_3TagQZ5SpareRtzlF",
            "limits.polish<A where A: limits.Garage, A.Car: limits.Vehicle, A.Car: limits.Tagged, A.Spare == A.Car.Tag>(A) -> ()",
        ),
        (
            "_$s6limits5county4Base_3CarQZxAA5FleetRzAA7VehicleCAERBAC_5SpareRMzClF",
            "limits.count<A where A: limits.Fleet, A.Base.Car: limits.Vehicle, A.Base.Spare: AnyObject>(A) -> A.Base.Car",
        ),
        ("_$s6limits4PairVAARlzCRl_CrlE4bothyyF", "(extension in limits):limits.Pair< where A: AnyObject, B: AnyObject>.both() -> ()"),
    ] {
        assert_eq!(dm(symbol), want);
    }
}

/// Every place the type can stand in, for each kind; the names are made up, the texts Apple's.
#[test]
fn each_kind_of_requirement_takes_a_parameter_or_a_type_nested_in_one() {
    for (code, want) in [
        ("AA3FooC1T_1URCz", "A.T.U: main.Foo"),
        ("AA3FooC1TQzRB", "A.T: main.Foo"),
        ("SHxRQ", "A: Swift.Hashable"),
        ("1T_1URMzC", "A.T.U: AnyObject"),
        ("xRLC", "A: AnyObject"),
        ("1TRj_z", "A.T: ~Swift.Copyable"),
        ("1T_1URJ0_z", "A.T.U: ~Swift.Escapable"),
        ("1TQzRI_", "A.T: ~Swift.Copyable"),
        ("Ri1_z", "A: ~Swift.<bit 2>"),
        // Layouts only the standard library's own code asks for.
        ("RlzT", "A: _Trivial"),
        ("Rlze63_", "A: _Trivial(64)"),
        ("RlzE63_7_", "A: _Trivial(64, 8)"),
        ("Rlzm63_", "A: _TrivialAtMost(64)"),
        ("RlzM63_7_", "A: _TrivialAtMost(64, 8)"),
        ("RlzR", "A: _RefCountedObject"),
        ("RlzN", "A: _NativeRefCountedObject"),
        ("RlzD", "A: _NativeClass"),
        ("RlzU", "A: _UnknownLayout"),
    ] {
        assert_eq!(requirement(code), want, "{code}");
    }
}

/// A path of names ends at the one with a `_` after it: a protocol or module named before that is
/// not a part of the path.
#[test]
fn a_nested_type_requirement_reads_only_its_own_names() {
    assert_eq!(requirement("AA3Foo1T_1URPz"), "A.T.U: main.Foo");
    assert_eq!(requirement("s5Error1T_1U1VRPz"), "A.T.U.V: Swift.Error");
}

#[test]
fn a_requirement_without_its_operands_is_invalid() {
    for code in [
        "SiRz",     // not a protocol
        "SidRbz",   // a variadic parameter's type
        "SiMaRbz",  // a metadata symbol
        "SiRb",     // no parameter
        "1T_Rcz",   // no class
        "SiRCz",    // no path of names
        "1TRMzC",   // a path that doesn't end
        "Si_1TRCz", // nor begin
        "Rlz_",     // no such layout
        "Rlze",     // a layout without its size
        "Riz",      // no protocol to leave out
    ] {
        let symbol = format!("$s4main1fyyx{code}lF");
        let d = demangle(&symbol);
        assert_eq!(d.status, Status::Invalid, "{symbol}: {:?}", d.demangled);
    }
}
