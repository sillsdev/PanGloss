use pg_lexicon::*;

#[test]
fn id_guid_and_date_vectors() {
    let id = EntryId::from_bytes([0; 16]);
    assert_eq!(id.as_str(), "pgl_AAAAAAAAAAAAAAAAAAAAAA");
    assert_eq!(id.to_dotnet_guid_bytes().unwrap(), [0; 16]);
    let bytes = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    assert_eq!(
        EntryId::from_bytes(bytes).to_dotnet_guid_bytes().unwrap(),
        [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15]
    );
    assert_eq!(
        LexicalDate::parse("2026-07-22 12:00:00.123")
            .unwrap()
            .as_str(),
        "2026-07-22 12:00:00.123"
    );
    let id = EntryId::from_bytes(bytes);
    assert_eq!(
        id.to_dotnet_guid_string().unwrap(),
        "00010203-0405-0607-0809-0a0b0c0d0e0f"
    );
    assert_eq!(
        EntryId::from_dotnet_guid_string("00010203-0405-0607-0809-0a0b0c0d0e0f").unwrap(),
        id
    );
    assert!(serde_json::from_str::<EntryId>(r#""pgl_bad""#).is_err());
    assert!(EntryId::parse("pgl_AAAAAAAAAAAAAAAAAAAAAB").is_err());
    assert!(EntryId::from_dotnet_guid_string("000102030405-0607-0809-0a0b0c0d0e0f").is_err());
    assert!(serde_json::from_str::<LexicalDate>(r#""2026-02-29 12:00:00.123""#).is_err());
    assert!(LexicalDate::parse("2024-02-29 23:59:59.999").is_ok());
    assert!(LexicalDate::parse("2024-01-01 24:00:00.000").is_err());
    assert!(LexicalDate::parse("0000-02-29 00:00:00.000").is_ok());
    assert!(LexicalDate::parse("1900-02-29 00:00:00.000").is_err());
    assert!(LexicalDate::parse("2000-02-29 00:00:00.000").is_ok());
    assert!(LexicalDate::parse("2026-00-10 00:00:00.000").is_err());
    assert!(LexicalDate::parse("2026-13-10 00:00:00.000").is_err());
    assert!(LexicalDate::parse("2026-01-00 00:00:00.000").is_err());
    assert!(LexicalDate::parse("2026-04-31 00:00:00.000").is_err());
    assert!(LexicalDate::parse("2026-04-30 00:00:00.000").is_ok());
    assert!(LexicalDate::parse("2026-01-01 23:59:59.999").is_ok());
    assert!(LexicalDate::parse("2026-01-01 23:59:60.000").is_err());
    assert!(LexicalDate::parse("2026-01-01 23:60:00.000").is_err());
    assert!(LexicalDate::parse("2026-01-01T12:00:00.000").is_err());
    assert!(LexicalDate::parse("2026/01/01 12:00:00.000").is_err());
    assert!(LexicalDate::parse("2026-01-01 12-00-00.000").is_err());
    assert!(LexicalDate::parse("2026-01-01 12:00:00:000").is_err());
    assert!(LexicalDate::parse("2026-01-01 12:00:00.00").is_err());
    assert!(LexicalDate::parse("2026-01-01 12:00:00.0000").is_err());
    assert!(LexicalDate::parse("2026-01-01 12:00:00.00٢").is_err());
    assert!(LexicalDate::parse("٢026-01-01 12:00:00.000").is_err());
    let err = LexicalDate::parse("bad").unwrap_err();
    assert_eq!(err.code, "invalid_date");
    assert_eq!(err.message, "expected UTC yyyy-MM-dd HH:mm:ss.fff");
}

#[test]
fn production_sources_generate_valid_values() {
    let mut ids = OsIdSource;
    assert_eq!(ids.next_128().unwrap().len(), 16);
    let mut clock = UtcClock;
    assert_eq!(clock.now().as_str().len(), 23);
}
