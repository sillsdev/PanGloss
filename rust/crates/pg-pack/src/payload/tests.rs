use super::*;

#[test]
fn header_round_trips_and_validates_body_slice() {
    let fp = type_fingerprint("RuntimePayload{v:u32,entries:Vec<Entry>}");
    let header = PayloadHeader {
        encoding: PayloadEncoding::Postcard,
        format_version: 2,
        type_fingerprint: fp,
    };
    let wrapped = wrap_payload(header, b"\x01\x02\x03");
    assert_eq!(wrapped.len(), PAYLOAD_HEADER_LEN + 3);

    let (decoded, body) = decode_payload_header(&wrapped).unwrap();
    assert_eq!(decoded, header);
    assert_eq!(body, b"\x01\x02\x03");

    let checked = validate_payload_header(&wrapped, PayloadEncoding::Postcard, 2, fp).unwrap();
    assert_eq!(checked, b"\x01\x02\x03");
}

#[test]
fn header_refuses_truncated_magic_encoding_reserved_and_mismatches() {
    let fp = type_fingerprint("schema-a");
    let other_fp = type_fingerprint("schema-b");
    assert_ne!(fp, other_fp);
    assert_eq!(fp, type_fingerprint("schema-a"));

    let header = PayloadHeader {
        encoding: PayloadEncoding::Postcard,
        format_version: 3,
        type_fingerprint: fp,
    };
    let valid = wrap_payload(header, b"ok");

    assert_eq!(
        decode_payload_header(&valid[..PAYLOAD_HEADER_LEN - 1]),
        Err(PgPackError::TooShort {
            what: "payload header",
            expected: PAYLOAD_HEADER_LEN,
            available: PAYLOAD_HEADER_LEN - 1,
        })
    );

    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert_eq!(
        decode_payload_header(&bad_magic),
        Err(PgPackError::BadPayloadMagic {
            expected: PAYLOAD_HEADER_MAGIC,
            found: *b"XGPL",
        })
    );

    let mut bad_encoding = valid.clone();
    bad_encoding[4] = 99;
    assert_eq!(
        decode_payload_header(&bad_encoding),
        Err(PgPackError::UnknownPayloadEncoding { found: 99 })
    );

    let mut bad_reserved = valid.clone();
    bad_reserved[6] = 1;
    assert_eq!(
        decode_payload_header(&bad_reserved),
        Err(PgPackError::NonZeroPayloadReserved {
            reserved: [0, 1, 0],
        })
    );

    assert_eq!(
        validate_payload_header(&valid, PayloadEncoding::Json, 3, fp),
        Err(PgPackError::PayloadEncodingMismatch {
            expected: 1,
            found: 2,
        })
    );
    assert_eq!(
        validate_payload_header(&valid, PayloadEncoding::Postcard, 4, fp),
        Err(PgPackError::PayloadVersionMismatch {
            expected: 4,
            found: 3,
        })
    );
    assert_eq!(
        validate_payload_header(&valid, PayloadEncoding::Postcard, 3, other_fp),
        Err(PgPackError::PayloadTypeFingerprintMismatch)
    );
}
