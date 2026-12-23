use air::{Air, Contract, DefaultResolver, Id, Instance, Name, Output, Request, RequestType, Resolver, Response, Secret};
use air_server::Client;
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, fs::OpenOptions, io::Write,
    os::unix::fs::OpenOptionsExt, path::{Path, PathBuf}, sync::Arc, time::Duration};
use tokio::{sync::mpsc,task::JoinSet};
use crate::{identity::{self, Result}, wire::{ChatRoom, MessageContent}};

pub fn id_string(id: Id) -> String {hex::encode(id.as_ref())}
#[derive(Clone, Copy, Debug)]
enum Route {Catalog(RequestType), Room(Id)}
enum Event {Response(Route, Response), Closed}

async fn start_request(tasks: &mut JoinSet<()>, client: &Arc<Client>, tx: &mpsc::Sender<Event>, route: Route, request: Request) {
    let client = client.clone();
    let tx = tx.clone();
    while tasks.try_join_next().is_some() {}
    tasks.spawn(async move {
        let responses = client.send(request).await;
        loop {
            match responses.recv().await {
                Ok(response) => {
                    let persistent = matches!(&response, Response::Read(_, None));
                    if tx.send(Event::Response(route,response)).await.is_err() || !persistent {return;}
                }
                Err(_) => {let _ = tx.send(Event::Closed).await; return;}
            }
        }
    });
}
#[derive(Clone, Debug)]
pub enum Mode {Discover {group: String}, Watch {root: String, initial_backfill: usize}}
#[derive(Serialize, Deserialize, Default)]
struct Cursor {room: String, initialized: bool, seen: HashSet<String>}
#[derive(Serialize, Deserialize, Debug)]
struct Notice {room: String, id: String, author: String, timestamp_ns: u64, priority: bool, text: String}
fn priority(text: &str) -> bool {
    let t=text.to_lowercase();
    ["@bot","@dot","gus' dot","bug","crash","blocker","urgent","decision","please review","help needed"]
        .iter().any(|pattern|t.contains(pattern))
}
struct Delivery {dir: PathBuf, cursor: Cursor, backfill: usize}
impl Delivery {
    fn new(dir: &Path, root: String, backfill: usize) -> Result<Self> {
        let path = dir.join("cursor.json");
        let cursor = if path.exists() {serde_json::from_slice::<Cursor>(&identity::read_private(&path)?)?}
        else {Cursor {room:root.clone(), ..Default::default()}};
        if cursor.room != root {return Err("cursor belongs to a different room; use a distinct state directory".into());}
        Ok(Self {dir:dir.to_path_buf(),cursor,backfill:backfill.min(50)})
    }
    fn settle(&mut self, me: Name, root: &str, room: &ChatRoom) -> Result<()> {
        if root != self.cursor.room || !room.members.contains(&me) || room.left.is_some() {return Ok(());}
        let mut messages: Vec<_> = room.messages.iter().filter(|m|
            m.author != me && !m.hidden_from.contains(&me) && matches!(&m.body, MessageContent::Text(_))).collect();
        messages.sort_by_key(|m|(m.timestamp,m.id));
        let oldest = if self.cursor.initialized {0} else {messages.len().saturating_sub(self.backfill)};
        let mut changed=false;
        for (i,m) in messages.into_iter().enumerate() {
            let id=id_string(m.id);
            if self.cursor.seen.contains(&id) {continue;}
            if i>=oldest {
                let MessageContent::Text(t)=&m.body else {continue};
                let text:String=t.chars().take(8192).collect();
                let notice=Notice {room:root.into(),id:id.clone(),author:m.author.to_string(),
                    timestamp_ns:m.timestamp,priority:priority(&text),text};
                let mut q=OpenOptions::new().create(true).append(true).mode(0o600)
                    .open(self.dir.join("queue.jsonl"))?;
                serde_json::to_writer(&mut q,&notice)?;
                q.write_all(b"\n")?;
                q.sync_all()?;
            }
            self.cursor.seen.insert(id);
            changed=true;
        }
        if changed || !self.cursor.initialized {
            self.cursor.initialized=true;
            identity::atomic_write(&self.dir,"cursor.json",&serde_json::to_vec(&self.cursor)?)?;
        }
        Ok(())
    }
}
async fn session(secret: &Secret, dir: &Path, mode: &Mode) -> Result<()> {
    let me=secret.name();
    let mut resolver=DefaultResolver::default();
    let server=tokio::time::timeout(Duration::from_secs(30),resolver.resolve(Name::orange_me(),None)).await?;
    let client=Arc::new(tokio::time::timeout(Duration::from_secs(30),
        Client::new((*server).clone(),"wss")).await?.map_err(|_|"AIR connection failed")?);
    let mut air=Air::new(secret.clone()).map_err(|_|"AIR catalog initialization failed")?;
    eprintln!("AIR transport connected.");
    let (tx,mut rx)=mpsc::channel(128);
    let mut tasks=JoinSet::new();
    let mut catalog_ready=false;
    let mut rooms:HashMap<Id,Instance<ChatRoom>>=HashMap::new();
    let mut displayed=HashSet::new();
    let mut delivery=match mode {
        Mode::Watch {root,initial_backfill}=>Some(Delivery::new(dir,root.clone(),*initial_backfill)?),
        Mode::Discover {..}=>None,
    };
    for (kind,req) in air.start() {start_request(&mut tasks,&client,&tx,Route::Catalog(kind),req).await;}
    loop {
        match rx.recv().await.ok_or("AIR response channel closed")? {
            Event::Closed=>return Err("AIR transport closed; reconnect".into()),
            Event::Response(Route::Catalog(kind),response)=>{
                if matches!(&response,Response::InvalidSignature) {return Err("AIR rejected catalog request".into());}
                if !catalog_ready && matches!(kind,RequestType::Storage)
                    && matches!(&response,Response::Read(_,None)) {
                    catalog_ready=true;
                    eprintln!("AIR catalog synchronized.");
                }
                if let Some(location)=air.response(&mut resolver,kind,response).await
                    && location.contract==<ChatRoom as Contract>::id()
                {
                    let id=Id::hash(&location);
                    if !rooms.contains_key(&id) {
                        if rooms.len()>=128 {return Err("room limit exceeded; refusing unlimited subscriptions".into());}
                        let mut instance=Instance::<ChatRoom>::receive(secret.clone(),location)
                            .map_err(|_|"chat instance initialization failed")?;
                        let req=instance.start();
                        rooms.insert(id,instance);
                        start_request(&mut tasks,&client,&tx,Route::Room(id),req).await;
                    }
                }
                for (kind,req) in air.requests() {start_request(&mut tasks,&client,&tx,Route::Catalog(kind),req).await;}
            }
            Event::Response(Route::Room(id),response)=>{
                if matches!(&response,Response::InvalidSignature) {return Err("AIR rejected room request".into());}
                let instance=rooms.get_mut(&id).ok_or("unknown room route")?;
                let result=instance.response(&mut resolver,response).await;
                // Wait for subscription acknowledgment to avoid outputting a partial history.
                if matches!(result,Output::Subscribed)
                    && let Some(room)=instance.confirmed()
                    && room.members.contains(&me) && room.left.is_none()
                    && let Some(group)=room.group.as_ref()
                {
                    let root=id_string(room.previous.first().copied().unwrap_or(id));
                    if let Mode::Discover {group: requested}=mode && group.name==*requested && displayed.insert(root.clone()) {
                        println!("{}",serde_json::json!({"room_id":root,"name":group.name}));
                    }
                    if let Some(delivery)=delivery.as_mut() {delivery.settle(me,&root,room)?;}
                }
                if let Some(req)=instance.request() {start_request(&mut tasks,&client,&tx,Route::Room(id),req).await;}
            }
        }
    }
}
pub async fn discover(secret:&Secret,dir:&Path,group:String,seconds:u64)->Result<()> {
    match tokio::time::timeout(Duration::from_secs(seconds.clamp(1,120)),session(secret,dir,&Mode::Discover {group})).await {
        Ok(r)=>r, Err(_)=>Ok(()),
    }
}
pub async fn watch(secret:&Secret,dir:&Path,root:String,initial_backfill:usize)->Result<()> {
    if root.len()!=64 || hex::decode(&root).is_err() {return Err("invalid room id".into());}
    let mode=Mode::Watch {root,initial_backfill};
    let mut delay=Duration::from_secs(1);
    loop {
        tokio::select!{
            _=tokio::signal::ctrl_c()=>return Ok(()),
            result=session(secret,dir,&mode)=>{
                if let Err(err)=result {eprintln!("Connection/session ended: {err}");}
                tokio::time::sleep(delay).await;
                delay=(delay*2).min(Duration::from_secs(60));
            }
        }
    }
}
pub fn pending(dir:&Path,limit:usize)->Result<()> {
    let path=dir.join("queue.jsonl");
    if !path.exists() {println!("[]"); return Ok(());}
    let ack_path=dir.join("ack.json");
    let ack:HashSet<String>=if ack_path.exists(){serde_json::from_slice(&identity::read_private(&ack_path)?)?}else{HashSet::new()};
    let content=String::from_utf8(identity::read_private(&path)?)?;
    let mut seen=HashSet::new();
    let mut pending=Vec::<Notice>::new();
    for line in content.lines() {
        let Ok(n)=serde_json::from_str::<Notice>(line) else {continue};
        if !ack.contains(&n.id) && seen.insert(n.id.clone()) {pending.push(n);}
        if pending.len()>=limit.clamp(1,100) {break;}
    }
    println!("{}",serde_json::to_string(&pending)?);
    Ok(())
}
pub fn acknowledge(dir:&Path,ids:&[String])->Result<()> {
    if ids.iter().any(|id|id.len()!=64||hex::decode(id).is_err()){return Err("invalid message id".into());}
    let p=dir.join("ack.json");
    let mut ack:HashSet<String>=if p.exists(){serde_json::from_slice(&identity::read_private(&p)?)?}else{HashSet::new()};
    ack.extend(ids.iter().cloned());
    identity::atomic_write(dir,"ack.json",&serde_json::to_vec(&ack)?)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use std::fs;
    use super::*;
    use air::Metadata;
    use crate::wire::{ChatRoomAction,GroupDetails};
    #[test]
    fn no_private_or_duplicate_messages() {
        let dir=std::env::temp_dir().join(format!("orange-bot-test-{}",std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let me=Secret::new().name(); let other=Secret::new().name();
        let id=Id::random(); let root=id_string(id);
        let init=(id,Some(GroupDetails{name:"Test".into(),photo:None}),vec![me,other],vec![]);
        let mut room=ChatRoom::init(init,Metadata{signer:other,timestamp:1,confirmed:true});
        let msg=room.apply(ChatRoomAction::Send(Id::random(),MessageContent::Text("bug: synthetic".into())),Metadata{signer:other,timestamp:2,confirmed:true}).unwrap();
        room.apply(ChatRoomAction::Send(Id::random(),MessageContent::Text("own text".into())),Metadata{signer:me,timestamp:3,confirmed:true});
        let mut d=Delivery::new(&dir,root.clone(),10).unwrap();
        d.settle(me,&root,&room).unwrap(); d.settle(me,&root,&room).unwrap();
        let q=fs::read_to_string(dir.join("queue.jsonl")).unwrap();
        assert_eq!(q.lines().count(),1);
        assert!(q.contains("synthetic") && q.contains(&id_string(msg)) && !q.contains("own text"));
        fs::remove_dir_all(dir).unwrap();
    }
}
