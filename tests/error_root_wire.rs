use atto_compiler::{compile,compile_with_error_root_wire,sha256::hex_digest};
#[test]
fn literal_main_wire_binds_all_four_streams_and_preserves_guest(){
    let source="fnc main(): int { return 42; }";
    let (guest,b)=compile_with_error_root_wire(source,"src/main.atto").unwrap();
    assert_eq!(guest,compile(source).unwrap());
    assert_eq!(b.source_sha256,hex_digest(source.as_bytes()));
    assert_eq!(b.guest_sha256,hex_digest(&guest));
    assert_eq!(b.sites,format!("atto-error-sites-v1\tsrc/main.atto\t{}\tCOMPATIBILITY\tPARTIAL\nF\t0\t0\t0\t6d61696e\nN\t-1\tROOT\nN\t0\tGAP\nE\nZ\t1\t2\n",b.source_sha256));
    assert_eq!(b.calls,format!("atto-error-calls-v1\t{}\tPARTIAL\nZ\t0\n",hex_digest(b.sites.as_bytes())));
    assert_eq!(b.paths,format!("atto-path-outcomes-v1\t{}\t0\t0\tCLOSED\tPARTIAL\nN\t0\tRETURN\nZ\t1\t0\n",hex_digest(b.calls.as_bytes())));
    assert_eq!(b.obligations,format!("atto-path-obligations-v1\t{}\tPARTIAL\nN\t0\tRETURN\nZ\t0\t1\n",hex_digest(b.paths.as_bytes())));
    let (_,other)=compile_with_error_root_wire(&format!("{source}\n"),"src/main.atto").unwrap();
    assert_ne!(b.source_sha256,other.source_sha256);
    assert_ne!(b.obligations,other.obligations);
}
#[test]
fn malformed_source_or_unit_never_gets_wire(){
    for unit in ["","../main.atto","/main.atto","src//main.atto","src/main\t.atto"]{
        assert!(compile_with_error_root_wire("fnc main(): int { return 42; }",unit).is_err());
    }
    assert!(compile_with_error_root_wire("fnc main(): int { return true; }","src/main.atto").is_err());
}

#[test]
fn direct_checked_failures_preserve_channel_and_never_assert_discharge(){
    for (spelling,channel) in [("throw","THROW"),("raise","RAISE")]{
        let source=format!("fnc main(): int {{ {spelling} Error(\"failure\"); }}");
        let (guest,b)=compile_with_error_root_wire(&source,"src/main.atto").unwrap();
        assert_eq!(guest,compile(&source).unwrap());
        assert!(b.sites.contains(&format!("\t{channel}\n")));
        assert!(b.paths.contains(&format!("\t{channel}\t")));
        assert!(b.paths.contains("\tPROPAGATE\n"));
        assert!(b.paths.contains("\tGAP\n"));
        assert!(b.obligations.contains("\tISSUE\t0\n"));
        assert!(b.obligations.contains("\tTRANSFER\t0\n"));
        // Frozen portable four-stream contract for the narrow direct-event lane.
        // The constructor hint remains backend-local and unattested.
        let source_digest=hex_digest(source.as_bytes());
        let sites=format!("atto-error-sites-v1\tsrc/main.atto\t{source_digest}\tCOMPATIBILITY\tPARTIAL\nF\t0\t0\t0\t6d61696e\nN\t-1\tROOT\nN\t0\tGAP\nN\t0\t{channel}\nE\nZ\t1\t3\n");
        let calls=format!("atto-error-calls-v1\t{}\tPARTIAL\nZ\t0\n",hex_digest(sites.as_bytes()));
        let paths=format!("atto-path-outcomes-v1\t{}\t0\t0\tCLOSED\tPARTIAL\nN\t0\tSTEP\t1\t2\nN\t1\tGAP\nN\t2\t{channel}\t1\t3\nN\t3\tPROPAGATE\nZ\t4\t4\n",hex_digest(calls.as_bytes()));
        let hint=hex_digest(format!("atto-rust-unverified-constructor-v1\n{source_digest}\nError\n").as_bytes());
        let obligations=format!("atto-path-obligations-v1\t{}\tPARTIAL\nO\t0\t2\t{channel}\t{hint}\nN\t0\tPASS\nN\t1\tGAP\nN\t2\tISSUE\t0\nN\t3\tTRANSFER\t0\nZ\t1\t4\n",hex_digest(paths.as_bytes()));
        assert_eq!(b.sites,sites);
        assert_eq!(b.calls,calls);
        assert_eq!(b.paths,paths);
        assert_eq!(b.obligations,obligations);
        assert!(!b.obligations.contains("\tCLAIM"));
        assert!(!b.obligations.contains("\tDISCHARGE"));
        assert!(!b.obligations.contains("\tTRAP"));
    }
    assert!(compile_with_error_root_wire("fnc main(): int { throw Error(42); }","src/main.atto").is_err());
}
