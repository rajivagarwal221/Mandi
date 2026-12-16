use stockcount::{Count, Entry, MAX_QTY};
use uuid::Uuid;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn entry(product: u128, counter: u128, qty: i64, at_ms: i64) -> Entry {
    Entry {
        product: id(product),
        counter: id(counter),
        qty,
        at_ms,
    }
}

#[test]
fn two_counters_offline_merge_into_one_count() {
    let (mut a, mut b) = (Count::new(), Count::new());
    // Both find the same product, in different places, and one of their own.
    a.set(&entry(1, 100, 10, 1)).unwrap();
    a.set(&entry(2, 100, 4, 2)).unwrap();
    b.set(&entry(1, 200, 5, 3)).unwrap();
    b.set(&entry(3, 200, 7, 4)).unwrap();
    let want = vec![
        entry(1, 100, 10, 1),
        entry(1, 200, 5, 3),
        entry(2, 100, 4, 2),
        entry(3, 200, 7, 4),
    ];

    let (from_a, from_b) = (a.save(), b.save());
    assert!(a.merge(&from_b).unwrap());
    assert!(b.merge(&from_a).unwrap());
    assert_eq!(a.entries(), want);
    assert_eq!(b.entries(), want);
    // Hearing the same thing again changes nothing.
    assert!(!a.merge(&from_b).unwrap());
    assert_eq!(a.entries(), want);
}

#[test]
fn a_correction_replaces_and_a_removal_removes() {
    let mut till = Count::new();
    till.set(&entry(1, 100, 10, 1)).unwrap();
    let mut server = Count::load(&till.save()).unwrap();
    till.set(&entry(1, 100, 9, 2)).unwrap();
    server.merge(&till.save()).unwrap();
    assert_eq!(server.entries(), [entry(1, 100, 9, 2)]);
    till.remove(id(1), id(100)).unwrap();
    server.merge(&till.save()).unwrap();
    assert_eq!(server.entries(), []);
}

#[test]
fn saved_counts_load_again() {
    let mut a = Count::new();
    a.set(&entry(1, 100, 0, 5)).unwrap();
    assert_eq!(Count::load(&a.save()).unwrap().entries(), a.entries());
    assert_eq!(Count::load(&[]).unwrap().entries(), []);
}

#[test]
fn rubbish_is_refused_and_leaves_the_count_alone() {
    use automerge::{AutoCommit, ObjType, ROOT, transaction::Transactable};
    let mut good = Count::new();
    good.set(&entry(1, 100, 3, 1)).unwrap();
    let before = good.entries();
    let doc = |f: &dyn Fn(&mut AutoCommit)| {
        let mut d = AutoCommit::new();
        f(&mut d);
        d.save()
    };
    let key = format!("{}/{}", id(1), id(2));
    for bad in [
        b"hello".to_vec(),
        doc(&|d| d.put(ROOT, "title", "3@1").unwrap()),
        doc(&|d| d.put(ROOT, &key, "three@1").unwrap()),
        doc(&|d| d.put(ROOT, &key, "-1@1").unwrap()),
        doc(&|d| d.put(ROOT, &key, format!("{}@1", MAX_QTY + 1)).unwrap()),
        doc(&|d| d.put(ROOT, &key, 3i64).unwrap()),
        doc(&|d| drop(d.put_object(ROOT, &key, ObjType::Map).unwrap())),
    ] {
        assert!(Count::load(&bad).is_err());
        assert!(good.merge(&bad).is_err());
        assert_eq!(good.entries(), before);
    }
    assert!(good.set(&entry(1, 100, MAX_QTY + 1, 1)).is_err());
    assert!(good.set(&entry(1, 100, -1, 1)).is_err());
}
