//! Timed run of the proxy: 1,000 small requests and one 10 MB streamed body, against the fake upstream on loopback.
//! The numbers are printed with `--nocapture`. They bound what the front adds on this machine; they are not a promise.
mod common;

use std::time::{Duration, Instant};

use common::{fake_upstream, get, send_raw, start_front};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxy_latency_and_throughput() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();

    let mut latencies: Vec<Duration> = Vec::with_capacity(1000);
    let started = Instant::now();
    for _ in 0..1000 {
        let request = Instant::now();
        let reply = send_raw(port, &get("/small", port, "")).await;
        assert_eq!(reply.status, 200);
        latencies.push(request.elapsed());
    }
    let total = started.elapsed();
    latencies.sort();
    let p50 = latencies[latencies.len() / 2];
    let p99 = latencies[latencies.len() * 99 / 100];
    eprintln!(
        "perf: 1000 small proxied requests (new connection each, ~{} bytes reply): total {:.1} ms, {:.0} req/s, p50 {:.2} ms, p99 {:.2} ms",
        "upstream ok /small\n".len(),
        total.as_secs_f64() * 1000.0,
        1000.0 / total.as_secs_f64(),
        p50.as_secs_f64() * 1000.0,
        p99.as_secs_f64() * 1000.0,
    );

    let started = Instant::now();
    let reply = send_raw(port, &get("/big", port, "")).await;
    let elapsed = started.elapsed();
    assert_eq!(reply.body.len(), 10 * 1024 * 1024);
    eprintln!(
        "perf: 10 MB streamed through the proxy: {:.1} ms, {:.0} MB/s",
        elapsed.as_secs_f64() * 1000.0,
        10.0 / elapsed.as_secs_f64(),
    );
    front.shutdown().await;
}
