use orange_bot::wire;
mod identity;
mod client;

use identity::Result;
use std::path::Path;
#[tokio::main]
async fn main()->Result<()> {
    let args:Vec<String>=std::env::args().skip(1).collect();
    let dir=identity::state_dir()?;
    match args.first().map(String::as_str) {
        Some("link-key")=>identity::link_key(&dir),
        Some("import") if args.len()==3=>identity::import_identity(&dir,Path::new(&args[1]),args[2].parse().map_err(|_|"invalid expected AirName")?),
        Some("status")=>{println!("{}",identity::load(&dir)?.name()); Ok(())},
        Some("discover") if args.len()>=2=>client::discover(&identity::load(&dir)?,&dir,args[1].clone(),args.get(2).and_then(|v|v.parse().ok()).unwrap_or(30)).await,
        Some("watch") if args.len()>=2=>client::watch(&identity::load(&dir)?,&dir,args[1].clone(),args.get(2).and_then(|v|v.parse().ok()).unwrap_or(0)).await,
        Some("pending-count")=>client::pending_count(&dir),
        Some("pending")=>client::pending(&dir,args.get(1).and_then(|v|v.parse().ok()).unwrap_or(25)),
        Some("ack") if args.len()>=2=>client::acknowledge(&dir,&args[1..]),
        _=>{eprintln!("orange-bot link-key | import <sealed envelope> <expected AirName> | status | discover <exact group name> [seconds] | watch <room-id> [initial backfill] | pending-count | pending [limit] | ack <message-id>..."); Ok(())}
    }
}
