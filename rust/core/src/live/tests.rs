use super::*;
use crate::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use tempfile::TempDir;

const BASE: u64 = 0x4321;

fn endpoint() -> (TempDir, PathBuf, LiveHost, LiveClient) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("buffer.ce-debug");
    let image = Snapshot::new(BASE, vec![1, 2, 3, 4, 5, 6]).unwrap();
    let host = LiveHost::create(
        &path,
        image,
        vec![
            LiveRange {
                address: BASE + 1,
                len: 2,
            },
            LiveRange {
                address: BASE + 4,
                len: 1,
            },
        ],
    )
    .unwrap();
    let client = LiveClient::connect(&path).unwrap();
    (directory, path, host, client)
}

fn patch(address: u64, bytes: &[u8]) -> Patch {
    Patch {
        address,
        bytes: bytes.to_vec(),
    }
}

#[test]
fn commits_all_patches_and_rejects_stale_clients() {
    let (_directory, _path, mut host, client) = endpoint();
    let before = client.read().unwrap();
    let other = client.clone();
    let request = client
        .submit(
            before.generation,
            &[patch(BASE + 4, &[11]), patch(BASE + 1, &[9, 10])],
        )
        .unwrap();
    assert_eq!(client.read().unwrap().snapshot.bytes(), &[1, 2, 3, 4, 5, 6]);
    assert!(
        other
            .submit(before.generation, &[patch(BASE + 1, &[7])])
            .is_err()
    );
    let receipt = host.poll().unwrap().unwrap();
    assert_eq!(receipt.request_id, request);
    assert!(receipt.accepted);
    let after = other.read().unwrap();
    assert_eq!(after.generation, before.generation + 1);
    assert_eq!(after.receipt, Some(receipt));
    assert_eq!(after.snapshot.bytes(), &[1, 9, 10, 4, 11, 6]);
    assert!(
        other
            .submit(before.generation, &[patch(BASE + 1, &[7])])
            .is_err()
    );
    assert!(host.poll().unwrap().is_none());
}

#[test]
fn host_revalidates_stale_and_forged_requests() {
    let (_directory, path, mut host, client) = endpoint();
    let request = client.submit(1, &[patch(BASE + 1, &[9])]).unwrap();
    let update = Snapshot::new(BASE, vec![7; 6]).unwrap();
    host.publish(update).unwrap();
    assert_eq!(
        host.poll().unwrap(),
        Some(LiveReceipt {
            request_id: request,
            accepted: false,
        })
    );
    let current = client.read().unwrap();
    assert!(
        client
            .submit(current.generation, &[patch(BASE, &[0])])
            .is_err()
    );
    assert!(
        client
            .submit(current.generation, &[patch(BASE + 1, &[9, 9, 9])])
            .is_err()
    );
    assert!(
        client
            .submit(
                current.generation,
                &[patch(BASE + 1, &[9, 9]), patch(BASE + 2, &[9])]
            )
            .is_err()
    );
    let file = open_endpoint(&path, true).unwrap();
    let forged = encode_request(
        current.generation,
        &[patch(BASE, &[0]), patch(BASE + 4, &[0])],
    );
    locked(&file, true, |file| {
        host.header.write_request(file, 2, &forged)
    })
    .unwrap();
    assert_eq!(
        host.poll().unwrap(),
        Some(LiveReceipt {
            request_id: 2,
            accepted: false
        })
    );
    assert_eq!(host.state().snapshot.bytes(), &[7; 6]);
    locked(&file, true, |file| {
        host.header.write_request(file, 3, &[0xff; 12])
    })
    .unwrap();
    assert_eq!(
        host.poll().unwrap(),
        Some(LiveReceipt {
            request_id: 3,
            accepted: false
        })
    );
    assert_eq!(host.state().snapshot.bytes(), &[7; 6]);
}

#[test]
fn locks_fail_fast_and_non_endpoints_are_untouched() {
    let (directory, path, mut host, client) = endpoint();
    let file = open_endpoint(&path, true).unwrap();
    file.try_lock().unwrap();
    for result in [client.read().map(|_| ()), host.poll().map(|_| ())] {
        assert!(
            matches!(result, Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock)
        );
    }
    file.unlock().unwrap();
    assert!(client.read().is_ok());
    let unrelated = directory.path().join("unrelated.bin");
    let original = vec![b'q'; 3000];
    fs::write(&unrelated, &original).unwrap();
    assert!(LiveClient::connect(&unrelated).is_err());
    assert!(LiveHost::create(&unrelated, host.state().snapshot.clone(), vec![]).is_err());
    assert_eq!(fs::read(unrelated).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn rejects_symlink_and_pins_original_file_across_copy_replacement() {
    use std::os::unix::fs::symlink;

    let (directory, path, mut host, client) = endpoint();
    let link_path = directory.path().join("link");
    symlink(&path, &link_path).unwrap();
    assert!(LiveClient::connect(&link_path).is_err());
    let original = fs::read(&path).unwrap();
    fs::rename(&path, directory.path().join("previous.ce-debug")).unwrap();
    fs::write(&path, &original).unwrap();
    let replacement = LiveClient::connect(&path).unwrap();
    let request_id = client.submit(1, &[patch(BASE + 1, &[4])]).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(
        host.poll().unwrap(),
        Some(LiveReceipt {
            request_id,
            accepted: true
        })
    );
    assert_eq!(client.read().unwrap().snapshot.bytes(), &[1, 4, 3, 4, 5, 6]);
    assert_eq!(
        replacement.read().unwrap().snapshot.bytes(),
        &[1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn supports_last_address_and_rejects_out_of_bounds_ranges() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("max.ce-debug");
    let image = Snapshot::new(u64::MAX - 1, vec![0, 0]).unwrap();
    assert!(
        LiveHost::create(
            &path,
            image.clone(),
            vec![LiveRange {
                address: u64::MAX,
                len: 2
            }]
        )
        .is_err()
    );
    let mut host = LiveHost::create(
        &path,
        image,
        vec![LiveRange {
            address: u64::MAX,
            len: 1,
        }],
    )
    .unwrap();
    let client = LiveClient::connect(&path).unwrap();
    client.submit(1, &[patch(u64::MAX, &[8])]).unwrap();
    assert!(host.poll().unwrap().unwrap().accepted);
    assert_eq!(client.read().unwrap().snapshot.bytes(), &[0, 8]);
}
