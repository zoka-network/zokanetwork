//! How long a light wallet takes to read `/scan2` pages: the same
//! `LightWallet::add_page_for` that ZKAPriv's engine and the web wallet run,
//! without the app around it. Built for the phone with cargo-ndk and run there
//! over `adb shell`, the node's API reached through `adb reverse`; or run on a
//! PC against the same node, to compare.
//!
//! ```text
//! cargo ndk -t armeabi-v7a build --release --example read_pages
//! adb reverse tcp:9405 tcp:9405
//! adb shell /data/local/tmp/read_pages http://127.0.0.1:9405 FROM TO [COUNT] [BIRTH] [ADDRESSES]
//! ```
//!
//! Pages of COUNT blocks (100 is what ZKAPriv asks for; 1 gives the cost of
//! each block alone), from FROM to TO. BIRTH is the wallet's first block (a
//! wallet opens outputs only from there on: 1 is one restored from its
//! phrase). ADDRESSES is how many of its seed's addresses it reads for (one
//! decryption per output and address). The seed is fixed and owns nothing on
//! the chain: every output is tried and none opens, which is what a wallet
//! pays for almost every output it reads. One JSON line per page, then a
//! summary.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Instant;

use zoka_pq_pool::light::LightWallet;
use zoka_pq_pool::scan::ScanPage2;
use zoka_pq_pool::wallet::Account;

fn get(base: &str, path: &str) -> Result<Vec<u8>, String> {
    let host = base
        .strip_prefix("http://")
        .ok_or("only http:// (adb reverse or a node on this machine)")?
        .trim_end_matches('/');
    let mut stream = TcpStream::connect(host).map_err(|e| format!("connect {host}: {e}"))?;
    // HTTP/1.0: the node answers with the whole body and closes, no chunks.
    write!(stream, "GET {path} HTTP/1.0\r\nHost: {host}\r\nAccept: */*\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).map_err(|e| e.to_string())?;
    let end = reply
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("no HTTP header")?;
    let head = String::from_utf8_lossy(&reply[..end]).to_string();
    let status = head.lines().next().unwrap_or_default().to_string();
    if !status.contains(" 200") {
        let body = String::from_utf8_lossy(&reply[end + 4..]).chars().take(200).collect::<String>();
        return Err(format!("{path}: {status} {body}"));
    }
    Ok(reply.split_off(end + 4))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("read_pages http://HOST:PORT FROM TO [COUNT=100] [BIRTH=1] [ADDRESSES=1]");
        std::process::exit(2);
    }
    let base = &args[0];
    let from: u32 = args[1].parse().expect("FROM");
    let to: u32 = args[2].parse().expect("TO");
    let count: u32 = args.get(3).map_or(100, |a| a.parse().expect("COUNT"));
    let birth: u32 = args.get(4).map_or(1, |a| a.parse().expect("BIRTH"));
    let addresses: u32 = args.get(5).map_or(1, |a| a.parse().expect("ADDRESSES"));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());

    // The network comes from the first page, so the same build reads any chain.
    let first = ScanPage2::decode(&get(base, "/scan2?from=1&count=1").expect("page 1"))
        .expect("decode page 1");
    let network = first.network;
    let seed = [7u8; 32];
    let accounts: Vec<Account> = (0..addresses)
        .map(|i| Account::from_seed(&seed, network, i).expect("account"))
        .collect();
    let mut wallet = LightWallet::new(network, birth).expect("wallet");
    wallet.set_addresses(addresses).expect("addresses");

    // A wallet starts at block 1: the blocks before FROM are read first, not
    // measured, so the tree is the one the measured pages extend.
    let started = Instant::now();
    while wallet.next() < from {
        let n = (from - wallet.next()).min(100);
        let bytes = get(base, &format!("/scan2?from={}&count={n}", wallet.next())).expect("page");
        let page = ScanPage2::decode(&bytes).expect("decode");
        wallet.add_page_for(&accounts, &page).expect("add page");
    }
    let before = started.elapsed().as_secs_f64();

    let (mut download, mut decode, mut add, mut bytes_total, mut outputs_total, mut blocks_total) =
        (0f64, 0f64, 0f64, 0usize, 0usize, 0u32);
    while wallet.next() <= to {
        let at = wallet.next();
        let n = (to + 1 - at).min(count);
        let t0 = Instant::now();
        let bytes = get(base, &format!("/scan2?from={at}&count={n}")).expect("page");
        let t1 = Instant::now();
        let page = ScanPage2::decode(&bytes).expect("decode");
        let t2 = Instant::now();
        let outputs: usize = page
            .blocks
            .iter()
            .flat_map(|b| &b.transactions)
            .map(|tx| tx.outputs.len())
            .sum();
        let blocks = page.blocks.len() as u32;
        wallet.add_page_for(&accounts, &page).expect("add page");
        let t3 = Instant::now();
        let (dl, dc, ad) = (
            (t1 - t0).as_secs_f64() * 1e3,
            (t2 - t1).as_secs_f64() * 1e3,
            (t3 - t2).as_secs_f64() * 1e3,
        );
        println!(
            "{{\"from\":{at},\"blocks\":{blocks},\"outputs\":{outputs},\"bytes\":{},\"download_ms\":{dl:.1},\"decode_ms\":{dc:.1},\"add_ms\":{ad:.1}}}",
            bytes.len()
        );
        download += dl;
        decode += dc;
        add += ad;
        bytes_total += bytes.len();
        outputs_total += outputs;
        blocks_total += blocks;
        if blocks == 0 {
            break;
        }
    }
    let t0 = Instant::now();
    let state = wallet.encode().expect("encode");
    let encode = t0.elapsed().as_secs_f64() * 1e3;
    println!(
        "{{\"summary\":true,\"threads\":{threads},\"addresses\":{addresses},\"birth\":{birth},\"count\":{count},\
\"before_s\":{before:.2},\"blocks\":{blocks_total},\"outputs\":{outputs_total},\"bytes\":{bytes_total},\
\"download_ms\":{download:.0},\"decode_ms\":{decode:.0},\"add_ms\":{add:.0},\
\"add_ms_per_block\":{:.1},\"add_us_per_output\":{:.1},\"state_bytes\":{},\"encode_ms\":{encode:.1},\"next\":{}}}",
        add / f64::from(blocks_total.max(1)),
        add * 1e3 / outputs_total.max(1) as f64,
        state.len(),
        wallet.next()
    );
}
