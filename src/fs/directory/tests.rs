//! Directory listing and folder-size tests.

use super::*;

#[cfg(test)]
mod dir_enum_cache_tests {
    use super::{
        stats_survive_refresh, DirCache, InvalidationPort as _, ListingPort as _, RawDirEntry,
        RealBackend,
    };
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn raw(name: &str, attributes: u32, is_symlink: bool) -> RawDirEntry {
        RawDirEntry {
            name: OsString::from(name),
            path: PathBuf::from(name),
            attributes,
            is_dir: attributes & super::FILE_ATTR_DIRECTORY != 0,
            is_symlink,
            size: 0,
            created: None,
            accessed: None,
            modified: None,
            metadata_ok: true,
            target_resolved: true,
            cloud_status: crate::cloud_sync::CloudFileStatus::default(),
        }
    }

    #[test]
    fn attribute_flags_drive_visibility_and_link_checks() {
        assert!(!raw("plain.txt", 0, false).is_hidden());
        assert!(raw(".dotfile", 0, false).is_hidden());
        assert!(raw("hidden.txt", super::FILE_ATTR_HIDDEN, false).is_hidden());
        assert!(!raw("plain.txt", 0, false).is_system());
        assert!(raw("sys", super::FILE_ATTR_SYSTEM, false).is_system());
        assert!(!raw("plain.txt", 0, false).is_link());
        assert!(raw("link", super::FILE_ATTR_REPARSE_POINT, false).is_link());
        assert!(raw("link", 0, true).is_link());
    }

    #[test]
    fn cloud_files_placeholders_are_not_treated_as_filesystem_links() {
        let mut placeholder = raw("online-folder", super::FILE_ATTR_REPARSE_POINT, false);
        placeholder.cloud_status = crate::cloud_sync::CloudFileStatus {
            availability: crate::cloud_sync::CloudAvailability::OnlineOnly,
            sync: crate::cloud_sync::CloudSyncState::InSync,
            pinned: false,
        };

        assert!(!placeholder.is_link());
        assert!(raw("junction", super::FILE_ATTR_REPARSE_POINT, false).is_link());
    }

    #[test]
    fn refresh_invalidates_subtree_and_ancestors_only() {
        let refreshed = PathBuf::from(r"C:\root\changed");
        assert!(!stats_survive_refresh(&refreshed, &refreshed));
        assert!(!stats_survive_refresh(
            &PathBuf::from(r"C:\root\changed\child"),
            &refreshed
        ));
        assert!(!stats_survive_refresh(
            &PathBuf::from(r"C:\root"),
            &refreshed
        ));
        assert!(!stats_survive_refresh(&PathBuf::from(r"C:\"), &refreshed));
        assert!(stats_survive_refresh(
            &PathBuf::from(r"C:\root\sibling"),
            &refreshed
        ));
        assert!(stats_survive_refresh(
            &PathBuf::from(r"C:\other"),
            &refreshed
        ));
    }

    #[test]
    fn dir_cache_bounds_listings_and_drops_subtrees() {
        let mut cache = DirCache::new();
        for index in 0..(DirCache::MAX_LISTINGS + 10) {
            let path = PathBuf::from(format!(r"C:\cache-test-{index}"));
            cache.get_or_scan(&path, Vec::new);
        }
        assert!(cache.map.len() <= DirCache::MAX_LISTINGS);
        assert!(!cache.map.contains_key(&PathBuf::from(r"C:\cache-test-0")));
        assert!(cache.map.contains_key(&PathBuf::from(format!(
            r"C:\cache-test-{}",
            DirCache::MAX_LISTINGS + 9
        ))));

        let mut cache = DirCache::new();
        cache.get_or_scan(&PathBuf::from(r"C:\tree"), Vec::new);
        cache.get_or_scan(&PathBuf::from(r"C:\tree\child"), Vec::new);
        cache.get_or_scan(&PathBuf::from(r"C:\keep"), Vec::new);
        cache.remove_subtree(&PathBuf::from(r"C:\tree"));
        assert!(!cache.map.contains_key(&PathBuf::from(r"C:\tree")));
        assert!(!cache.map.contains_key(&PathBuf::from(r"C:\tree\child")));
        assert!(cache.map.contains_key(&PathBuf::from(r"C:\keep")));
    }

    #[test]
    fn exact_listing_refresh_keeps_cached_child_listings() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-exact-refresh-{stamp}")),
        );
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(root.join("before.txt"), b"before").unwrap();
        std::fs::write(child.join("child-before.txt"), b"before").unwrap();

        let mut backend = RealBackend::new();
        let _ = backend.read_dir(&root, crate::fs::ListingOptions::default());
        let _ = backend.read_dir(&child, crate::fs::ListingOptions::default());
        std::fs::write(root.join("after.txt"), b"after").unwrap();
        std::fs::write(child.join("child-after.txt"), b"after").unwrap();

        let case_variant = PathBuf::from(root.to_string_lossy().to_uppercase());
        backend.invalidate(&crate::operation_impact::MutationImpact::from_locations(
            [case_variant],
            [],
        ));
        assert!(backend
            .cached_directory(&root, crate::fs::ListingOptions::default())
            .is_none());
        let cached_child = backend
            .cached_directory(&child, crate::fs::ListingOptions::default())
            .expect("an exact refresh preserves descendant rows");
        assert!(cached_child
            .iter()
            .any(|entry| entry.view.name == "child-before.txt"));
        assert!(!cached_child
            .iter()
            .any(|entry| entry.view.name == "child-after.txt"));

        let refreshed_parent = backend.read_dir(&root, crate::fs::ListingOptions::default());
        assert!(refreshed_parent
            .iter()
            .any(|entry| entry.view.name == "after.txt"));
        assert!(!backend
            .read_dir(&child, crate::fs::ListingOptions::default())
            .iter()
            .any(|entry| entry.view.name == "child-after.txt"));
        std::fs::write(child.join("child-latest.txt"), b"latest").unwrap();
        backend.invalidate(&crate::operation_impact::MutationImpact::from_locations(
            [child.clone()],
            [],
        ));
        assert!(backend
            .cached_directory(&child, crate::fs::ListingOptions::default())
            .is_none());
        assert!(backend
            .read_dir(&child, crate::fs::ListingOptions::default())
            .iter()
            .any(|entry| entry.view.name == "child-latest.txt"));
        backend.invalidate(&crate::operation_impact::MutationImpact::subtree(
            child.clone(),
        ));
        assert!(backend
            .cached_directory(&child, crate::fs::ListingOptions::default())
            .is_none());
        assert!(backend
            .cached_directory(&root, crate::fs::ListingOptions::default())
            .is_some());
    }

    #[test]
    fn scan_tree_aggregates_subtree_totals() {
        use super::{scan_tree_alone, ScanMessage, ScanTask};
        use std::collections::HashMap;
        use std::sync::atomic::AtomicU64;
        use std::sync::mpsc;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-scan-tree-{stamp}")),
        );
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("a.txt"), [0u8; 10]).unwrap();
        std::fs::write(root.join("b.txt"), [0u8; 20]).unwrap();
        std::fs::write(sub.join("c.txt"), [0u8; 5]).unwrap();

        let task = ScanTask {
            root: root.to_path_buf(),
            generation: 7,
            calculate_ssd: true,
            calculate_hdd: true,
            focus: None,
            stamp: 0,
        };
        let generation = AtomicU64::new(7);
        let (tx, rx) = mpsc::sync_channel(64);
        scan_tree_alone(&task, &generation, &tx);
        drop(tx);
        let mut stats = HashMap::new();
        for message in rx {
            if let ScanMessage::Stats {
                path,
                stats: Some(folder),
                ..
            } = message
            {
                stats.insert(path, folder);
            }
        }
        let root_stats = stats.get(root.path()).expect("root stats are reported");
        assert_eq!(root_stats.files, 3);
        assert_eq!(root_stats.folders, 2);
        assert_eq!(root_stats.bytes, 35);
        assert!(root_stats.complete);
        assert!(root_stats.known);
        let sub_stats = stats.get(&sub).expect("subfolder stats are reported");
        assert_eq!(sub_stats.files, 1);
        assert_eq!(sub_stats.folders, 0);
        assert_eq!(sub_stats.bytes, 5);
    }
}

#[cfg(all(test, windows))]
mod windows_dir_reader_tests {
    use super::{filetime_to_system_time, open_dir_reader};
    use std::time::{Duration, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::FILETIME;

    #[test]
    fn filetime_converts_at_epoch_boundaries() {
        let epoch = FILETIME {
            dwLowDateTime: 0xD53E_8000,
            dwHighDateTime: 0x019D_B1DE,
        };
        assert_eq!(filetime_to_system_time(epoch), Some(UNIX_EPOCH));
        assert_eq!(
            filetime_to_system_time(FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            }),
            None
        );
        // One tick before the Unix epoch is not representable.
        let before_epoch = FILETIME {
            dwLowDateTime: 0xD53E_7FFF,
            dwHighDateTime: 0x019D_B1DE,
        };
        assert_eq!(filetime_to_system_time(before_epoch), None);
        // 1.5 seconds after the epoch keeps sub-second precision.
        let ticks = 116_444_736_000_000_000u64 + 15_000_000;
        let after = FILETIME {
            dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        assert_eq!(
            filetime_to_system_time(after),
            Some(UNIX_EPOCH + Duration::new(1, 500_000_000))
        );
    }

    #[test]
    fn reader_lists_entries_with_find_record_metadata() {
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-dir-reader-{stamp}")),
        );
        let sub = root.join("sub");
        let empty = root.join("empty");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(root.join("file.txt"), "12345678").unwrap();

        let mut entries: Vec<_> = open_dir_reader(&root)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        let names: Vec<_> = entries.iter().map(|entry| entry.name_lossy()).collect();
        assert_eq!(names, vec!["empty", "file.txt", "sub"]);
        assert!(!names.iter().any(|name| name == "." || name == ".."));
        let file = entries
            .iter()
            .find(|entry| entry.name_lossy() == "file.txt")
            .unwrap();
        assert!(!file.is_dir);
        assert_eq!(file.size, 8);
        assert!(file.modified.is_some());
        let dir = entries
            .iter()
            .find(|entry| entry.name_lossy() == "sub")
            .unwrap();
        assert!(dir.is_dir);

        let empty_entries: Vec<_> = open_dir_reader(&empty)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(empty_entries.is_empty());
        assert!(open_dir_reader(&root.join("missing")).is_err());
    }
}

#[cfg(test)]
mod folder_scan_tests {
    use super::{scan_tree_alone, FolderStats, ScanMessage, ScanTask};
    use std::sync::atomic::AtomicU64;
    use std::sync::mpsc::sync_channel;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn folder_sorting_uses_scanned_totals_before_and_after_cached_application() {
        let mut smaller = super::entry_for_parts(
            "small",
            true,
            0,
            None,
            None,
            None,
            crate::cloud_sync::CloudFileStatus::default(),
        );
        let mut larger = smaller.clone();
        super::apply_stats(
            &mut smaller,
            FolderStats {
                folders: 4101,
                files: 4201,
                bytes: 1_000_001,
                complete: true,
                known: true,
            },
        );
        super::apply_stats(
            &mut larger,
            FolderStats {
                folders: 4102,
                files: 4202,
                bytes: 1_000_002,
                complete: true,
                known: true,
            },
        );
        // The formatted values are identical. Sorting must retain raw precision.
        assert_eq!(smaller.view.size, larger.view.size);
        assert_eq!(smaller.view.folders, larger.view.folders);
        assert_eq!(smaller.view.files, larger.view.files);
        let unknown = super::entry_for_parts(
            "pending",
            true,
            0,
            None,
            None,
            None,
            crate::cloud_sync::CloudFileStatus::default(),
        );
        for key in [
            crate::SortKey::Size,
            crate::SortKey::Folders,
            crate::SortKey::Files,
            crate::SortKey::TotalItems,
            crate::SortKey::FolderUsage,
        ] {
            for ascending in [true, false] {
                let order = crate::listing_sort::compare_file_entries(
                    &smaller,
                    &larger,
                    key,
                    ascending,
                    crate::FolderOrder::Mixed,
                );
                assert_eq!(order.is_lt(), ascending);
                assert!(crate::listing_sort::compare_file_entries(
                    &unknown,
                    &smaller,
                    key,
                    ascending,
                    crate::FolderOrder::Mixed
                )
                .is_gt());
            }
        }
        super::apply_stats(
            &mut larger,
            FolderStats {
                known: false,
                ..FolderStats::default()
            },
        );
        assert!(
            larger.folder_totals.is_none(),
            "unknown updates clear stale totals"
        );
    }

    #[test]
    fn partial_child_stats_propagate_and_cannot_look_complete() {
        let mut parent = FolderStats::default();
        parent.add_child(FolderStats {
            folders: 2,
            files: 3,
            bytes: 40,
            complete: false,
            known: true,
        });
        assert_eq!(parent.folders, 3);
        assert_eq!(parent.files, 3);
        assert_eq!(parent.bytes, 40);
        assert!(!parent.complete);
        assert!(parent.known);
    }

    #[test]
    fn subtree_open_failure_is_marked_unknown_instead_of_an_exact_zero() {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-size-missing-{id}")),
        );
        let generation = AtomicU64::new(1);
        let (tx, rx) = sync_channel(2);
        scan_tree_alone(
            &ScanTask {
                root: root.to_path_buf(),
                generation: 1,
                calculate_ssd: true,
                calculate_hdd: true,
                focus: None,
                stamp: 0,
            },
            &generation,
            &tx,
        );
        let stats = rx
            .try_iter()
            .find_map(|message| match message {
                ScanMessage::Stats { path, stats, .. } if path.as_path() == root.path() => stats,
                _ => None,
            })
            .unwrap();
        assert!(!stats.complete);
        assert!(!stats.known);
    }

    #[test]
    fn directory_links_are_not_followed_when_scanning_a_tree() {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-size-cycle-{id}")),
        );
        let child = root.join("child");
        std::fs::create_dir_all(&child).unwrap();
        let link = child.join("back-to-root");
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&root, &link).is_ok();
        #[cfg(not(windows))]
        let linked = std::os::unix::fs::symlink(&root, &link).is_ok();
        if linked {
            let generation = AtomicU64::new(1);
            let (tx, rx) = sync_channel(8);
            scan_tree_alone(
                &ScanTask {
                    root: root.to_path_buf(),
                    generation: 1,
                    calculate_ssd: true,
                    calculate_hdd: true,
                    focus: None,
                    stamp: 0,
                },
                &generation,
                &tx,
            );
            let updates = rx
                .try_iter()
                .filter_map(|message| match message {
                    ScanMessage::Stats {
                        path,
                        stats: Some(stats),
                        ..
                    } if path.as_path() == root.path() => Some(stats),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].folders, 1);
            assert!(updates[0].complete);
        }
    }
}

#[cfg(test)]
mod listing_benchmark {
    use super::*;
    use crate::{FilterMode, FolderOrder, SortKey};
    use std::time::Instant;

    fn summary(samples: &[f64]) -> String {
        let min = samples.iter().copied().fold(f64::INFINITY, f64::min);
        let max = samples.iter().copied().fold(0.0, f64::max);
        format!("min {min:.1} ms, max {max:.1} ms, runs {samples:.1?}")
    }

    /// Manual timing probe for the listing path (architecture P0.3). Run with
    /// `cargo test --release -- --ignored bench_listing --nocapture`.
    #[test]
    #[ignore = "manual benchmark; run with --release -- --ignored bench_listing --nocapture"]
    fn bench_listing_10k_rows() {
        const COUNT: usize = 10_000;
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-bench-listing-{}", std::process::id())),
        );
        std::fs::create_dir_all(&root).expect("create benchmark folder");
        for index in 0..COUNT {
            if index % 10 == 0 {
                std::fs::create_dir(root.join(format!("folder-{index:05}")))
                    .expect("create benchmark folder row");
            } else {
                std::fs::write(root.join(format!("file-{index:05}.txt")), b"x")
                    .expect("create benchmark file row");
            }
        }

        let mut read_ms = Vec::new();
        let mut sort_ms = Vec::new();
        let mut filter_ms = Vec::new();
        for _ in 0..5 {
            // A fresh backend per run, so each read scans the disk instead of
            // hitting the listing cache. The OS file cache stays warm.
            let mut backend = RealBackend::new();
            let started = Instant::now();
            let rows = backend.read_dir(&root, crate::fs::ListingOptions::default());
            read_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(rows.len(), COUNT);

            let mut sorted = rows.clone();
            let started = Instant::now();
            sorted.sort_by(|a, b| {
                crate::listing_sort::compare_file_entries(
                    a,
                    b,
                    SortKey::Name,
                    true,
                    FolderOrder::FoldersFirst,
                )
            });
            sort_ms.push(started.elapsed().as_secs_f64() * 1000.0);

            let started = Instant::now();
            let visible = rows
                .iter()
                .filter(|entry| crate::panels::item_visible(entry, FilterMode::All, true, true, ""))
                .count();
            filter_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(visible, COUNT);
        }

        println!("bench_listing read_dir {}", summary(&read_ms));
        println!("bench_listing sort {}", summary(&sort_ms));
        println!("bench_listing filter {}", summary(&filter_ms));
    }
}

#[cfg(test)]
mod size_priority_tests {
    use super::{FolderSizePort as _, RealBackend};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// Opening a folder whose ancestor is still being sized must not wait for
    /// that ancestor's walk to reach it. Here `home` is scanned first (as when
    /// its parent was shown), and `aaa-big` sorts ahead of `zz`, so the
    /// ancestor walk reaches `.t3\bin` last.
    #[test]
    fn a_shown_folder_is_sized_before_an_ancestor_walk_reaches_it() {
        let root = crate::test_support::TestPath::new(
            std::env::temp_dir().join(format!("drift-size-priority-{}", std::process::id())),
        );
        let home = root.join("home");
        let big = home.join("aaa-big");
        for index in 0..4_000 {
            let dir = big.join(format!("d{index:05}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("f.txt"), b"x").unwrap();
        }
        let t3 = home.join("zz").join(".t3");
        std::fs::create_dir_all(t3.join("bin")).unwrap();
        std::fs::write(t3.join("bin").join("tool.exe"), b"1234").unwrap();

        let mut backend = RealBackend::new();
        backend.request_sizes(&root, vec!["home".into()]);
        std::thread::sleep(Duration::from_millis(20));
        backend.request_sizes(&home, vec!["aaa-big".into(), "zz".into()]);
        backend.request_sizes(&t3, vec!["bin".into()]);

        let bin = t3.join("bin");
        let started = Instant::now();
        let mut order: Vec<PathBuf> = Vec::new();
        while started.elapsed() < Duration::from_secs(60) && !order.contains(&bin) {
            for update in backend.poll_sizes() {
                if update.path == bin || update.path == big {
                    order.push(update.path);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let waited = started.elapsed();
        println!("SIZE_PRIORITY bin after {waited:?}, order {order:?}");
        assert_eq!(
            order.first(),
            Some(&bin),
            "bin waited for the aaa-big walk ({waited:?})"
        );
    }

    /// Every worker is busy walking big folders of the previous view when a
    /// new folder is shown. A walk steps aside, so the new folder's small
    /// child is sized before any big walk ends.
    #[test]
    fn a_newly_shown_folder_does_not_wait_for_busy_workers() {
        let root = std::env::temp_dir().join(format!("drift-size-yield-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let names = ["big-a", "big-b", "big-c"];
        for name in names {
            for index in 0..3_000 {
                let dir = root.join(name).join(format!("d{index:05}"));
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("f.txt"), b"x").unwrap();
            }
        }
        let shown = root.join("next");
        std::fs::create_dir_all(shown.join("small")).unwrap();
        std::fs::write(shown.join("small").join("a.txt"), b"12").unwrap();

        let mut backend = RealBackend::new();
        backend.request_sizes(&root, names.iter().map(|name| name.to_string()).collect());
        std::thread::sleep(Duration::from_millis(30));
        backend.request_sizes(&shown, vec!["small".into()]);

        let small = shown.join("small");
        let bigs: Vec<PathBuf> = names.iter().map(|name| root.join(name)).collect();
        let started = Instant::now();
        let mut order: Vec<PathBuf> = Vec::new();
        while started.elapsed() < Duration::from_secs(60) && !order.contains(&small) {
            for update in backend.poll_sizes() {
                if update.path == small || bigs.contains(&update.path) {
                    order.push(update.path);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let waited = started.elapsed();
        drop(backend);
        let _ = std::fs::remove_dir_all(&root);
        println!("SIZE_YIELD small after {waited:?}, order {order:?}");
        assert_eq!(
            order.first(),
            Some(&small),
            "small waited for a big walk ({waited:?})"
        );
    }

    /// A folder is marked as calculating from the request until its scan
    /// ends, including a subfolder that an ancestor's walk will reach.
    #[test]
    fn a_folder_is_pending_until_its_scan_finishes() {
        let root = std::env::temp_dir().join(format!("drift-size-pending-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("child").join("inner")).unwrap();
        std::fs::write(root.join("child").join("inner").join("a.txt"), b"abc").unwrap();

        let mut backend = RealBackend::new();
        let child = root.join("child");
        let inner = child.join("inner");
        assert!(!backend.size_pending(&child), "nothing requested yet");
        backend.request_sizes(&root, vec!["child".into()]);
        assert!(backend.size_pending(&child));
        assert!(
            backend.size_pending(&inner),
            "the child's walk covers inner"
        );
        assert!(backend.take_size_pending_changed());

        let started = Instant::now();
        let mut finished = false;
        while started.elapsed() < Duration::from_secs(30) {
            backend.poll_sizes();
            if backend.take_size_pending_changed() && !backend.size_pending(&child) {
                finished = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(finished, "the scan finished and reported a pending change");
        assert!(!backend.size_pending(&child));
        assert!(!backend.size_pending(&inner));
        drop(backend);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod poisoned_queue_tests {
    use super::{QueueState, ScanQueue, ScanTask};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::{Arc, Condvar, Mutex};

    /// A panic while the queue lock is held poisons it. The queue must keep
    /// working afterwards instead of panicking on every later call.
    #[test]
    fn scan_queue_keeps_working_after_its_lock_is_poisoned() {
        let queue = Arc::new(ScanQueue {
            state: Mutex::new(QueueState {
                foreground: VecDeque::new(),
                pending: VecDeque::new(),
                stopped: false,
            }),
            ready: Condvar::new(),
        });
        let poisoner = Arc::clone(&queue);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.state.lock().unwrap();
            panic!("poison the scan queue lock");
        })
        .join();
        assert!(queue.state.is_poisoned());

        queue.push(ScanTask {
            root: PathBuf::from("after-poison"),
            generation: 1,
            calculate_ssd: false,
            calculate_hdd: false,
            focus: None,
            stamp: 0,
        });
        let state = queue
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert_eq!(state.pending.len(), 1);
    }
}
