use rust_cpp_ffi_engine::{Engine, KvError};

#[test]
fn crud_sequence_and_boundary_validation() {
    let engine = Engine::new(8, 64).expect("engine creation should succeed");

    let s1 = engine.put("acct:1001", b"{\"balance\":500}").unwrap();
    let s2 = engine.put("acct:1001", b"{\"balance\":750}").unwrap();
    assert!(s2 > s1, "sequence IDs must increase monotonically");

    let val = engine.get("acct:1001").unwrap().expect("key must exist");
    assert_eq!(&*val, b"{\"balance\":750}");
    assert_eq!(val.sequence(), s2);

    // Empty payload edge case (0-byte allocation safety across FFI)
    engine.put("acct:empty", b"").unwrap();
    let empty_val = engine.get("acct:empty").unwrap().unwrap();
    assert!(empty_val.is_empty());

    // Missing key
    assert!(engine.get("acct:missing").unwrap().is_none());

    // Boundary validation: empty key and oversized key (> 64 bytes)
    assert_eq!(engine.put("", b"x"), Err(KvError::InvalidArgument));
    let long_key = "k".repeat(65);
    assert_eq!(engine.put(long_key, b"x"), Err(KvError::InvalidArgument));

    // Delete & re-verify
    assert!(engine.delete("acct:1001").unwrap());
    assert!(!engine.delete("acct:1001").unwrap());
    assert!(engine.get("acct:1001").unwrap().is_none());

    let stats = engine.stats().unwrap();
    assert_eq!(stats.total_keys, 1);
}

#[cfg(feature = "tokio-async")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tokio_async_batch_and_concurrent_reads() {
    use rust_cpp_ffi_engine::AsyncEngine;

    let svc = AsyncEngine::new(16, 128).unwrap();
    let mut tasks = Vec::new();

    for t in 0..16_u32 {
        let client = svc.clone();
        tasks.push(tokio::spawn(async move {
            let batch: Vec<(Vec<u8>, Vec<u8>)> = (0..25_u32)
                .map(|i| {
                    (
                        format!("tx:{t}:{i}").into_bytes(),
                        format!("{{\"task\":{t},\"idx\":{i}}}").into_bytes(),
                    )
                })
                .collect();
            client.put_batch(batch).await.unwrap();

            for i in 0..25_u32 {
                let got = client
                    .get(format!("tx:{t}:{i}").into_bytes())
                    .await
                    .unwrap()
                    .expect("committed batch entry must be readable");
                assert_eq!(&*got, format!("{{\"task\":{t},\"idx\":{i}}}").as_bytes());
            }
        }));
    }

    for task in tasks {
        task.await.unwrap();
    }

    let stats = svc.stats().unwrap();
    assert_eq!(stats.total_keys, 400);
}
