//! The Update button's path: the lab's Python starts, its lines arrive, and the app can read the file it leaves.

use northbook::daily::{Daily, lab, update};
use std::time::Duration;

#[test]
#[ignore = "runs the lab's Python, which goes online for new prices"]
fn update_works_the_ideas_out_again() {
    let lab = lab().expect("the lab is not in the folder above");
    let file = lab.join("data/signal.json");
    let written = || std::fs::metadata(&file).and_then(|m| m.modified()).ok();
    let before = written();
    let rx = update(lab.clone(), || {});
    let mut lines = vec![];
    let end = loop {
        match rx.recv_timeout(Duration::from_secs(600)).expect("the lab went quiet for ten minutes") {
            Ok(l) => lines.push(l),
            Err(e) => break e,
        }
    };
    assert_eq!(end, None, "{lines:?}");
    assert!(!lines.is_empty() && written() > before, "{lines:?}");
    let d = Daily::load(Some(file)).expect("the app can't read the new file");
    println!("{} ideas for the open on {}, from prices up to {}. The lab said: {}", d.ideas.len(), d.trade_on, d.asof, lines.join(" / "));
}

#[test]
fn a_lab_that_is_not_there_says_so() {
    let rx = update("C:/nowhere/at/all".into(), || {});
    assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap_err().unwrap().starts_with("Could not start the lab's Python"));
}
