//! `license-server` command-line entry point.

use std::collections::HashMap;
use std::net::SocketAddr;

use anyhow::{anyhow, bail, Context};
use license_server::{LicenseServer, ServerConfig};

const USAGE: &str = "\
XDM licence server

USAGE:
  license-server serve         --data DIR [--listen 127.0.0.1:8787] [--rate-limit N]
                               [--token-ttl-secs N] [--trust-proxy] [--insecure-cookies]
  license-server create-admin  --data DIR --user NAME --password PASS [--role owner|admin|support]
  license-server create-license --data DIR --type lifetime|annual|monthly|trial|subscription
                               --email EMAIL [--days N]
  license-server public-key    --data DIR

OPTIONS:
  --data DIR            Data directory (database + secrets). Env: DP_DATA_DIR. Default ./data
  --listen ADDR         Listen address. Env: DP_LISTEN. Default 127.0.0.1:8787
  --rate-limit N        Requests per minute per client IP on /v1/* (0 = off). Default 60
  --token-ttl-secs N    Entitlement token lifetime. Default 259200 (3 days)
  --trust-proxy         Take the client IP from X-Forwarded-For (only behind your own proxy)
  --insecure-cookies    Do not mark admin cookies Secure (local HTTP development only)
  --password PASS       Admin password; may also be given in env DP_ADMIN_PASSWORD
";

const SWITCHES: &[&str] = &["--trust-proxy", "--insecure-cookies", "--help", "-h"];

struct Args {
    values: HashMap<String, String>,
    switches: Vec<String>,
}

impl Args {
    fn parse(raw: &[String]) -> anyhow::Result<Self> {
        let mut values = HashMap::new();
        let mut switches = Vec::new();
        let mut it = raw.iter();
        while let Some(a) = it.next() {
            if SWITCHES.contains(&a.as_str()) {
                switches.push(a.clone());
            } else if let Some((k, v)) = a.split_once('=').filter(|(k, _)| k.starts_with("--")) {
                values.insert(k.to_string(), v.to_string());
            } else if a.starts_with("--") {
                let v = it.next().ok_or_else(|| anyhow!("{a} needs a value"))?;
                values.insert(a.clone(), v.clone());
            } else {
                bail!("unexpected argument {a:?}");
            }
        }
        Ok(Self { values, switches })
    }

    fn get(&self, key: &str, env: Option<&str>) -> Option<String> {
        self.values.get(key).cloned().or_else(|| env.and_then(|e| std::env::var(e).ok()).filter(|v| !v.is_empty()))
    }

    fn require(&self, key: &str, env: Option<&str>) -> anyhow::Result<String> {
        self.get(key, env).ok_or_else(|| anyhow!("missing required option {key}"))
    }

    fn has(&self, switch: &str) -> bool {
        self.switches.iter().any(|s| s == switch)
    }

    fn config(&self) -> anyhow::Result<ServerConfig> {
        let mut cfg = ServerConfig::new(self.get("--data", Some("DP_DATA_DIR")).unwrap_or_else(|| "./data".into()));
        if let Some(n) = self.get("--rate-limit", Some("DP_RATE_LIMIT")) {
            cfg.rate_limit_per_minute = n.parse().context("--rate-limit must be a number")?;
        }
        if let Some(n) = self.get("--token-ttl-secs", Some("DP_TOKEN_TTL_SECS")) {
            cfg.token_ttl_secs = n.parse().context("--token-ttl-secs must be a number")?;
        }
        Ok(cfg)
    }
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = raw.split_first() else {
        print!("{USAGE}");
        return Ok(());
    };
    let args = Args::parse(rest)?;
    if args.has("--help") || args.has("-h") || cmd == "help" || cmd == "--help" || cmd == "-h" {
        print!("{USAGE}");
        return Ok(());
    }
    match cmd.as_str() {
        "serve" => serve(&args).await,
        "create-admin" => {
            let server = LicenseServer::open(args.config()?)?;
            let user = args.require("--user", None)?;
            let password = args.require("--password", Some("DP_ADMIN_PASSWORD"))?;
            let role = args.get("--role", None).unwrap_or_else(|| "owner".into());
            server.create_admin(&user, &password, &role)?;
            println!("Admin {user:?} created with role {role}.");
            Ok(())
        }
        "create-license" => {
            let server = LicenseServer::open(args.config()?)?;
            let ty = args.require("--type", None)?;
            let email = args.require("--email", None)?;
            let days =
                args.get("--days", None).map(|d| d.parse::<i64>().context("--days must be a number")).transpose()?;
            let key = server.create_license(&ty, &email, days)?;
            println!("{key}");
            eprintln!("Store this key safely: the server keeps only a hash of it.");
            Ok(())
        }
        "public-key" => {
            let server = LicenseServer::open(args.config()?)?;
            println!("{}", server.public_key_b64());
            Ok(())
        }
        other => bail!("unknown command {other:?}\n\n{USAGE}"),
    }
}

async fn serve(args: &Args) -> anyhow::Result<()> {
    let addr: SocketAddr = args
        .get("--listen", Some("DP_LISTEN"))
        .unwrap_or_else(|| "127.0.0.1:8787".into())
        .parse()
        .context("--listen must be an address like 127.0.0.1:8787")?;
    let cfg = args.config()?;
    let data_dir = cfg.data_dir.clone();
    let server = LicenseServer::open(cfg)?
        .with_trusted_proxy(args.has("--trust-proxy"))
        .with_secure_cookies(!args.has("--insecure-cookies"));
    let public_key = server.public_key_b64();
    let (bound, handle) = server.serve(addr).await?;
    eprintln!("license-server listening on http://{bound}");
    eprintln!("data directory: {}", data_dir.display());
    eprintln!("entitlement public key: {public_key}");
    if args.has("--insecure-cookies") {
        eprintln!("warning: admin cookies are not marked Secure; use only for local development");
    }
    tokio::select! {
        res = handle => { res.context("server task failed")?; }
        _ = shutdown_signal() => { eprintln!("shutting down"); }
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
    }
}
