use super::*;
use crate::engine::index::{Column, Line};
use base64::Engine;

#[test]
fn test_image_reaping() {
    let mut kg = KittyGraphics::new();
    kg.max_images = 2;
    kg.max_image_bytes = 10000;

    for id in 1..=2 {
        let data = KittyImageData::RawRgb {
            width: 1,
            height: 1,
            data: Arc::from([0, 0, 0]),
        };
        let img = Arc::new(KittyImage {
            id,
            image_number: None,
            unique_id: id as u64,
            data,
            texture: None,
            is_anonymous: true,
            transient: false,
            last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
        });
        kg.images.insert(id, img);
        kg.placements.push(Placement {
            image_id: id,
            placement_id: 0,
            point: Point::new(Line(id as i32), Column(0)),
            width: None,
            height: None,
            x_offset: 0,
            y_offset: 0,
            src_x: 0,
            src_y: 0,
            src_width: 1,
            src_height: 1,
            z_index: 0,
            visible_width: 1,
            visible_height: 1,
            unicode_placeholder: false,
        });
    }

    assert_eq!(kg.images.len(), 2);

    let id = 3;
    let data = KittyImageData::RawRgb {
        width: 1,
        height: 1,
        data: Arc::from([0, 0, 0]),
    };
    kg.images.insert(
        id,
        Arc::new(KittyImage {
            id,
            image_number: None,
            unique_id: id as u64,
            data,
            texture: None,
            is_anonymous: true,
            transient: false,
            last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
        }),
    );
    kg.placements.push(Placement {
        image_id: id,
        placement_id: 0,
        point: Point::new(Line(id as i32), Column(0)),
        width: None,
        height: None,
        x_offset: 0,
        y_offset: 0,
        src_x: 0,
        src_y: 0,
        src_width: 1,
        src_height: 1,
        z_index: 0,
        visible_width: 1,
        visible_height: 1,
        unicode_placeholder: false,
    });

    kg.reap_unused_images();
    assert_eq!(kg.images.len(), 2);
    assert!(!kg.images.contains_key(&1));
    assert!(kg.images.contains_key(&2));
    assert!(kg.images.contains_key(&3));

    assert_eq!(kg.placements.len(), 2);
    assert!(kg.placements.iter().all(|p| p.image_id != 1));
}

#[test]
fn test_lru_and_transient_eviction_priority() {
    let mut kg = KittyGraphics::new();
    kg.max_images = 2;
    kg.max_image_bytes = 10000;

    for id in 1..=3 {
        let data = KittyImageData::RawRgb {
            width: 1,
            height: 1,
            data: Arc::from([0, 0, 0]),
        };
        kg.images.insert(
            id,
            Arc::new(KittyImage {
                id,
                image_number: None,
                unique_id: id as u64,
                data,
                texture: None,
                is_anonymous: false,
                transient: false,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            }),
        );
        kg.reap_unused_images();
    }

    assert_eq!(kg.images.len(), 2);
    assert!(!kg.images.contains_key(&1));
    assert!(kg.images.contains_key(&2));
    assert!(kg.images.contains_key(&3));

    // A newer `N=1` transient unplaced image is evicted before older non-transient unplaced images.
    let transient_b64 = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3]);
    kg.handle_command(
        format!("Ga=t,i=4,N=1,f=24,s=1,v=1,q=2;{transient_b64}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert!(!kg.images.contains_key(&4));
    assert!(kg.images.contains_key(&2));
    assert!(kg.images.contains_key(&3));
}

#[test]
fn test_image_bytes_eviction() {
    let mut kg = KittyGraphics::new();
    kg.max_images = 100;
    kg.max_image_bytes = 10;

    for id in 1..=2 {
        let data = KittyImageData::RawRgb {
            width: 2,
            height: 1,
            data: Arc::from([0; 6]),
        };
        kg.images.insert(
            id,
            Arc::new(KittyImage {
                id,
                image_number: None,
                unique_id: id as u64,
                data,
                texture: None,
                is_anonymous: false,
                transient: false,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            }),
        );
    }

    kg.reap_unused_images();

    assert_eq!(kg.images.len(), 1);
    assert!(!kg.images.contains_key(&1));
    assert!(kg.images.contains_key(&2));
}

#[test]
fn test_decode_kitty_base64_padded_unpadded_and_simd_bulk() {
    assert_eq!(decode_kitty_base64(b"aGVsbG8=").unwrap(), b"hello");
    assert_eq!(decode_kitty_base64(b"aGVsbG8").unwrap(), b"hello");

    let expected: Vec<u8> = (0u8..=255).collect();
    let encoded_no_pad = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&expected);
    assert_eq!(
        decode_kitty_base64(encoded_no_pad.as_bytes()).unwrap(),
        expected
    );
}

#[test]
fn test_source_crop_subcell_offset_and_selective_placement_delete() {
    let mut kg = KittyGraphics::new();

    let raw_rgb = vec![128u8; 20 * 40 * 3];
    let payload = base64::engine::general_purpose::STANDARD.encode(&raw_rgb);
    let transmit = format!("Gq=2,a=t,i=500,f=24,s=20,v=40;{payload}");
    let (resp, cur) = kg.handle_command(transmit.as_bytes(), Point::new(Line(0), Column(0)));
    assert!(resp.is_none());
    assert!(cur.is_none());
    assert!(kg.images.contains_key(&500));
    assert!(kg.placements.is_empty());

    let slices = [
        (0, 0, 1u32, 0u32, 0u32, 10u32, 20u32),
        (0, 1, 2u32, 10u32, 0u32, 10u32, 20u32),
        (1, 0, 3u32, 0u32, 20u32, 10u32, 20u32),
        (1, 1, 4u32, 10u32, 20u32, 0u32, 0u32),
    ];
    for (line, col, pid, sx, sy, sw, sh) in slices {
        let cmd = format!(
            "Gq=2,a=p,i=500,p={pid},x={sx},y={sy},w={sw},h={sh},X=1,Y=2,c=1,r=1,z=-1,C=1;"
        );
        kg.handle_command(cmd.as_bytes(), Point::new(Line(line), Column(col)));
    }

    assert_eq!(kg.placements.len(), 4);
    assert_eq!(kg.placements[1].src_x, 10);
    assert_eq!(kg.placements[1].src_y, 0);
    assert_eq!(kg.placements[1].src_width, 10);
    assert_eq!(kg.placements[1].src_height, 20);
    assert_eq!(kg.placements[1].x_offset, 1);
    assert_eq!(kg.placements[1].y_offset, 2);
    assert_eq!(kg.placements[3].src_width, 10);
    assert_eq!(kg.placements[3].src_height, 20);

    // Selective delete `d=i,i=500,p=3` removes ONLY placement `p=3` while keeping `p=1,2,4`
    let (del_resp, _) = kg.handle_command(b"Ga=d,d=i,i=500,p=3;", Point::new(Line(0), Column(0)));
    assert!(del_resp.is_none(), "delete commands must not emit ;OK spam");
    let remaining_pids: Vec<u32> = kg.placements.iter().map(|p| p.placement_id).collect();
    assert_eq!(remaining_pids, vec![1, 2, 4]);
    assert!(kg.images.contains_key(&500));

    // Selective `d=I,i=500,p=4` removes `p=4` but retains image `500` while `p=1,2` still exist
    kg.handle_command(b"Gq=2,a=d,d=I,i=500,p=4;", Point::new(Line(0), Column(0)));
    assert_eq!(kg.placements.len(), 2);
    assert!(kg.images.contains_key(&500));

    // Unscoped `d=I,i=500` removes all remaining placements and frees image `500`
    kg.handle_command(b"Gq=2,a=d,d=I,i=500;", Point::new(Line(0), Column(0)));
    assert!(kg.placements.is_empty());
    assert!(!kg.images.contains_key(&500));
}

#[test]
fn test_quiet_levels_default_transmit_only_and_spec_error_codes() {
    let mut kg = KittyGraphics::new();

    // Omitting `a=` defaults to `a=t` (TransmitOnly) and `f=32` (4-byte RGBA)
    let rgba_b64 = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 128, 255]);
    let cmd = format!("Gi=77,s=1,v=1,q=1;{rgba_b64}");
    let (resp, cur) = kg.handle_command(cmd.as_bytes(), Point::new(Line(0), Column(0)));
    assert!(resp.is_none());
    assert!(cur.is_none());
    assert!(kg.placements.is_empty());
    assert!(matches!(
        kg.images.get(&77).unwrap().data,
        KittyImageData::RawRgba {
            width: 1,
            height: 1,
            ..
        }
    ));

    // `q=1` still reports ENOENT errors, whereas `q=2` suppresses errors too
    let (err_q1, _) = kg.handle_command(b"Ga=p,i=999999,q=1;", Point::new(Line(0), Column(0)));
    assert_eq!(
        err_q1.as_deref(),
        Some("\x1b_Gi=999999;ENOENT:image not found\x1b\\")
    );
    let (err_q2, _) = kg.handle_command(b"Ga=p,i=999999,q=2;", Point::new(Line(0), Column(0)));
    assert!(err_q2.is_none());

    // Specifying both `i` and `I` returns EINVAL
    let (both_err, _) = kg.handle_command(b"Ga=p,i=77,I=12;", Point::new(Line(0), Column(0)));
    assert_eq!(
        both_err.as_deref(),
        Some("\x1b_Gi=77;EINVAL:cannot specify both i and I\x1b\\")
    );

    // Unknown format (`f=999`) returns EINVAL instead of silently coercing to RGBA
    let dummy = base64::engine::general_purpose::STANDARD.encode([0u8; 16]);
    let (fmt_err, _) = kg.handle_command(
        format!("Ga=q,i=88,f=999,s=2,v=2;{dummy}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(
        fmt_err.as_deref(),
        Some("\x1b_Gi=88;EINVAL:unsupported pixel format\x1b\\")
    );
}

#[test]
fn test_indexed_color_formats_f8_and_f16_and_retransmit_placement_cleanup() {
    let mut kg = KittyGraphics::new();

    // 1. `f=8` (1 byte per pixel): 3x2 = 6 bytes
    let idx8_b64 = base64::engine::general_purpose::STANDARD.encode([0u8, 1, 248, 249, 252, 255]);
    let (resp8, _) = kg.handle_command(
        format!("Ga=T,i=201,f=8,s=3,v=2,C=1;{idx8_b64}").as_bytes(),
        Point::new(Line(2), Column(4)),
    );
    assert_eq!(resp8.as_deref(), Some("\x1b_Gi=201;OK\x1b\\"));
    assert_eq!(kg.placements.len(), 1);
    let img8 = kg.images.get(&201).expect("f=8 image stored");
    assert_eq!(img8.data.byte_len(), 6);
    assert!(matches!(
        img8.data,
        KittyImageData::Indexed {
            width: 3,
            height: 2,
            has_alpha: false,
            ..
        }
    ));

    // 2. Re-transmitting `i=201` with `a=t` and `f=16` (2 bytes per pixel: [index, alpha])
    //    must delete all previous placements of `i=201`.
    let idx16_b64 =
        base64::engine::general_purpose::STANDARD.encode([10u8, 255, 248, 0, 249, 128, 254, 64]);
    let (resp16, _) = kg.handle_command(
        format!("Ga=t,i=201,f=16,s=2,v=2;{idx16_b64}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(resp16.as_deref(), Some("\x1b_Gi=201;OK\x1b\\"));
    assert!(
        kg.placements.is_empty(),
        "re-transmitting data for an existing id must clear stale placements"
    );
    let img16 = kg.images.get(&201).expect("f=16 image stored");
    assert_eq!(img16.data.byte_len(), 8);
    assert!(matches!(
        img16.data,
        KittyImageData::Indexed {
            width: 2,
            height: 2,
            has_alpha: true,
            ..
        }
    ));
}

#[test]
fn test_kitty_050_feature_queries_preserve_in_flight_chunks() {
    let mut kg = KittyGraphics::new();

    // Start a 2-chunk `a=T` upload
    let full = base64::engine::general_purpose::STANDARD.encode([10u8, 20, 30]);
    let (c1, c2) = full.split_at(2);
    let (r1, _) = kg.handle_command(
        format!("Ga=T,i=55,f=24,s=1,v=1,m=1;{c1}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert!(r1.is_none());

    // Issue feature queries mid-upload:
    // - `e=T` echoes supported non-default keys (`U=1,C=1,f=8,o=z`), omits defaults (`f=32,t=d`)
    //   and unsupported relative placement (`P=9`).
    let (fq_t, _) = kg.handle_command(
        b"Ga=q,i=31,e=T,U=1,C=1,f=8,t=d,o=z,P=9;",
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(
        fq_t.as_deref(),
        Some("\x1b_Gi=31,e=T,U=1,C=1,f=8,o=z;OK\x1b\\")
    );

    // - `e=f` (animation frames) is unsupported -> `e` is omitted from reply
    let (fq_anim, _) = kg.handle_command(
        b"Ga=q,i=33,e=f,r=1,X=1;",
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(fq_anim.as_deref(), Some("\x1b_Gi=33;OK\x1b\\"));

    // - `e=d` is supported (`e=d` echoed), echoes `d=R`, and omits unsupported `d=f`
    let (fq_del, _) =
        kg.handle_command(b"Ga=q,i=34,e=d,d=R;", Point::new(Line(0), Column(0)));
    assert_eq!(fq_del.as_deref(), Some("\x1b_Gi=34,e=d,d=R;OK\x1b\\"));
    let (fq_del_anim, _) =
        kg.handle_command(b"Ga=q,i=35,e=d,d=f;", Point::new(Line(0), Column(0)));
    assert_eq!(fq_del_anim.as_deref(), Some("\x1b_Gi=35,e=d;OK\x1b\\"));

    // Finish the second chunk of `i=55` and verify it was completely undisturbed
    let (r2, _) = kg.handle_command(
        format!("Gm=0;{c2}").as_bytes(),
        Point::new(Line(1), Column(2)),
    );
    assert_eq!(r2.as_deref(), Some("\x1b_Gi=55;OK\x1b\\"));
    assert!(kg.images.contains_key(&55));
    assert_eq!(kg.placements.len(), 1);
    assert_eq!(kg.placements[0].point, Point::new(Line(1), Column(2)));
}

#[test]
fn test_delete_modes_range_and_cell_z_and_virtual_retention() {
    let mut kg = KittyGraphics::new();
    let px = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 0]);

    for (id, z, u_flag) in [(10u32, -1i32, 0u8), (15, 2, 0), (20, -1, 1)] {
        kg.handle_command(
            format!("Gq=2,a=T,i={id},f=24,s=1,v=1,c=2,r=2,z={z},U={u_flag},C=1;{px}").as_bytes(),
            Point::new(Line(0), Column(0)),
        );
    }
    assert_eq!(kg.placements.len(), 3);

    // `d=q,x=1,y=1,z=2` deletes only `i=15` at (1,1) with `z=2`
    kg.handle_command(b"Ga=d,d=q,x=1,y=1,z=2;", Point::new(Line(0), Column(0)));
    let ids: Vec<u32> = kg.placements.iter().map(|p| p.image_id).collect();
    assert_eq!(ids, vec![10, 20]);
    assert!(kg.images.contains_key(&15));

    // `d=A` clears visible placements (`i=10`) and frees unplaced data (`i=10`, `i=15`),
    // while preserving virtual placement `i=20` (`U=1`)!
    kg.handle_command(b"Ga=d,d=A;", Point::new(Line(0), Column(0)));
    assert_eq!(kg.placements.len(), 1);
    assert_eq!(kg.placements[0].image_id, 20);
    assert!(!kg.images.contains_key(&10));
    assert!(!kg.images.contains_key(&15));
    assert!(kg.images.contains_key(&20));

    // `d=R,x=18,y=25` deletes ID range `18..=25` including virtual placements and frees `i=20`
    kg.handle_command(b"Ga=d,d=R,x=18,y=25;", Point::new(Line(0), Column(0)));
    assert!(kg.placements.is_empty());
    assert!(!kg.images.contains_key(&20));
}

#[test]
fn test_file_slice_and_safe_tempfile_unlink_policy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut kg = KittyGraphics::new();

    // 1. Regular file outside `/tmp` or lacking `"tty-graphics-protocol"` MUST NOT be deleted by `t=t`,
    //    and `O=`/`S=` slice must read exact sub-range.
    let regular_file = dir.path().join("synthetic_pixels.bin");
    std::fs::write(&regular_file, [99u8, 88, 10, 20, 30, 77]).expect("write");
    let reg_b64 =
        base64::engine::general_purpose::STANDARD.encode(regular_file.to_str().unwrap());
    let (resp, _) = kg.handle_command(
        format!("Ga=t,i=301,t=t,f=24,s=1,v=1,O=2,S=3;{reg_b64}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(resp.as_deref(), Some("\x1b_Gi=301;OK\x1b\\"));
    assert!(
        regular_file.exists(),
        "t=t must NOT unlink files missing 'tty-graphics-protocol' marker"
    );
    if let KittyImageData::RawRgb { ref data, .. } = kg.images.get(&301).unwrap().data {
        assert_eq!(&**data, &[10, 20, 30]);
    } else {
        panic!("expected RawRgb");
    }

    // 2. File inside temp dir containing `tty-graphics-protocol` IS unlinked after `t=t` read
    let safe_tmp = dir.path().join("tty-graphics-protocol-fixture.bin");
    std::fs::write(&safe_tmp, [1u8, 2, 3]).expect("write");
    let safe_b64 = base64::engine::general_purpose::STANDARD.encode(safe_tmp.to_str().unwrap());
    let (resp2, _) = kg.handle_command(
        format!("Ga=q,i=302,t=t,f=24,s=1,v=1;{safe_b64}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(resp2.as_deref(), Some("\x1b_Gi=302;OK\x1b\\"));
    assert!(
        !safe_tmp.exists(),
        "valid tty-graphics-protocol temp file must be unlinked"
    );

    // 3. Sensitive `/dev/zero` or directory paths are rejected with uniform `EBADF:`
    let dev_b64 = base64::engine::general_purpose::STANDARD.encode("/dev/zero");
    let (err_dev, _) = kg.handle_command(
        format!("Ga=q,i=303,t=f,f=24,s=1,v=1,S=3;{dev_b64}").as_bytes(),
        Point::new(Line(0), Column(0)),
    );
    assert_eq!(
        err_dev.as_deref(),
        Some("\x1b_Gi=303;EBADF:Failed to read image file\x1b\\")
    );
}
