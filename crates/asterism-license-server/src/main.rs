//! Local-only developer operator commands; remote customer administration is separately scoped.
use asterism_license_server::{
    router,
    store::{self, Store},
};
use std::{
    env,
    path::{Path, PathBuf},
};

fn parse<T: std::str::FromStr>(v: &str) -> Result<T, &'static str> {
    v.parse().map_err(|_| "invalid_argument")
}
fn path(value: &str) -> Result<PathBuf, &'static str> {
    let p = PathBuf::from(value);
    if !p.is_absolute() {
        return Err("absolute_data_path_required");
    }
    // Never put actual signing material in the source tree.
    if p.ancestors().any(|a| a.join(".git").exists()) {
        return Err("repository_data_path_forbidden");
    }
    Ok(p)
}
async fn run() -> Result<(), &'static str> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [data, command, rest @ ..] = args.as_slice() else {
        return Err("usage");
    };
    let root = path(data)?;
    if command == "init" {
        if !rest.is_empty() {
            return Err("usage");
        }
        let server = Store::init(&root)?;
        println!("Initialized. Public key: {}", server.public_key());
        return Ok(());
    }
    let mut server = Store::open(&root)?;
    match (command.as_str(), rest) {
        ("serve", [port]) => {
            let port: u16 = parse(port)?;
            // The server is never bound to a public/network interface.
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .map_err(|_| "listen_failed")?;
            println!(
                "License server listening on {}",
                listener.local_addr().map_err(|_| "listen_failed")?
            );
            axum::serve(listener, router(server))
                .await
                .map_err(|_| "serve_failed")?;
        }
        ("create-customer", [id, limit]) => server.create_customer(id, parse(limit)?)?,
        ("set-customer", [id, active, limit]) => {
            server.set_customer(id, parse(active)?, parse(limit)?)?
        }
        ("set-entitlement", [customer, module, source, until, active]) => {
            server.set_entitlement(customer, module, source, parse(until)?, parse(active)?)?
        }
        ("issue-key", [customer, until]) => {
            let token = server.issue_key(customer, parse(until)?, store::now()?)?;
            // Explicit local operator action; not included in server logs.
            println!("{token}");
        }
        ("issue-customer-admin", [customer, until]) => {
            let credential = server.issue_customer_admin(customer, parse(until)?, store::now()?)?;
            println!("{credential}");
        }
        ("revoke-customer-admin", [customer]) => {
            server.revoke_customer_admin(customer, store::now()?)?
        }
        ("list-customers", []) => {
            println!(
                "{}",
                serde_json::to_string(&server.customers()?).map_err(|_| "encoding_failed")?
            );
        }
        ("list-devices", [customer]) => {
            println!(
                "{}",
                serde_json::to_string(&server.customer_devices(customer)?)
                    .map_err(|_| "encoding_failed")?
            );
        }
        ("replace-device", [customer, device, until]) => {
            let token = server.replace_device(customer, device, parse(until)?, store::now()?)?;
            // Explicit local operator action; the server never logs this token.
            println!("{token}");
        }
        ("revoke-device", [customer, device]) => {
            server.revoke_device(customer, device, store::now()?)?
        }
        ("backup", [target]) => server.backup(Path::new(&path(target)?))?,
        ("public-key", []) => println!("{}", server.public_key()),
        _ => return Err("usage"),
    }
    Ok(())
}
#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        if error == "usage" {
            eprintln!("Usage: asterism-license-server <absolute private data directory> <init|serve PORT|create-customer ID LIMIT|set-customer ID ACTIVE LIMIT|set-entitlement CUSTOMER MODULE SOURCE UNIX_EXPIRY ACTIVE|issue-key CUSTOMER UNIX_EXPIRY|issue-customer-admin CUSTOMER UNIX_EXPIRY|revoke-customer-admin CUSTOMER|list-customers|list-devices CUSTOMER|replace-device CUSTOMER DEVICE UNIX_EXPIRY|revoke-device CUSTOMER DEVICE|backup ABSOLUTE_DIRECTORY|public-key>");
        } else {
            eprintln!("License operation failed: {error}");
        }
        std::process::exit(1);
    }
}
