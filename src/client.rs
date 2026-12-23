use air::{Air, Contract, DefaultResolver, Id, Instance, Name, Output, Request, RequestType, Resolver, Response, Secret};
use air_server::Client;
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, fs, io,
    os::unix::fs::{DirBuilderExt,PermissionsExt}, path::{Path, PathBuf}, sync::Arc, time::Duration};
use tokio::{sync::mpsc,task::{AbortHandle,JoinSet}};
use crate::{identity::{self, Result}, wire::{ChatRoom, MessageContent}};

pub fn id_string(id: Id) -> String {hex::encode(id.as_ref())}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Route {Catalog(RequestType), Room(Id)}
enum Event {Response(Route, u64, Response), Closed(Route, u64)}

async fn start_request(tasks: &mut JoinSet<()>, active: &mut HashMap<Route,(u64,AbortHandle)>, generation: &mut u64, client: &Arc<Client>, tx: &mpsc::Sender<Event>, route: Route, request: Request) {
    let client = client.clone();
    let tx = tx.clone();
    while tasks.try_join_next().is_some() {}
    if let Some((_, prior))=active.remove(&route) {prior.abort();}
    *generation=generation.wrapping_add(1);
    let epoch=*generation;
    let task=tasks.spawn(async move {
        let responses = client.send(request).await;
        loop {
            match responses.recv().await {
                Ok(response) => {
                    let persistent = matches!(&response, Response::Read(_, None));
                    if tx.send(Event::Response(route,epoch,response)).await.is_err() || !persistent {return;}
                }
                Err(_) => {let _ = tx.send(Event::Closed(route,epoch)).await; return;}
            }
        }
    });
    active.insert(route,(epoch,task));
}
#[derive(Clone, Debug)]
pub enum Mode {Discover {group: String}, Watch {root: String, initial_backfill: usize}}
#[derive(Serialize, Deserialize, Default)]
struct Cursor {room: String, initialized: bool, seen: HashSet<String>}
#[derive(Serialize, Deserialize, Debug)]
struct Notice {room: String, id: String, author: String, timestamp_ns: u64, priority: bool, text: String}
fn priority(text: &str) -> bool {
    let t=text.to_lowercase();
    ["@bot","@dot","bug","crash","blocker","urgent","decision","please review","help needed"]
        .iter().any(|pattern|t.contains(pattern))
        || std::env::var("ORANGE_BOT_MENTIONS").ok().is_some_and(|mentions|
            mentions.split(',').map(str::trim).filter(|m|!m.is_empty())
                .any(|m|t.contains(&m.to_lowercase())))
}
fn queue_dir(dir: &Path) -> Result<PathBuf> {
    let q=dir.join("queue");
    if !q.exists() {fs::DirBuilder::new().mode(0o700).create(&q)?;}
    let info=fs::symlink_metadata(&q)?;
    if !info.is_dir() || info.file_type().is_symlink() || info.permissions().mode()&0o077!=0 {
        return Err("insecure queue directory".into());
    }
    Ok(q)
}
fn enqueue(dir:&Path,notice:&Notice)->Result<()> {
    let dir=queue_dir(dir)?;
    let name=format!("{}.json",notice.id);
    // The producer owns a single watcher for the room. A completed record is
    // published atomically; unexpected process exits never expose half JSON.
    if dir.join(&name).exists() {return Ok(());}
    identity::atomic_write(&dir,&name,&serde_json::to_vec(notice)?)?;
    Ok(())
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
                enqueue(&self.dir,&notice)?;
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
    let mut active=HashMap::new();
    let mut generation=0u64;
    let mut catalog_ready=false;
    let mut rooms:HashMap<Id,Instance<ChatRoom>>=HashMap::new();
    let mut displayed=HashSet::new();
    let mut delivery=match mode {
        Mode::Watch {root,initial_backfill}=>Some(Delivery::new(dir,root.clone(),*initial_backfill)?),
        Mode::Discover {..}=>None,
    };
    for (kind,req) in air.start() {start_request(&mut tasks,&mut active,&mut generation,&client,&tx,Route::Catalog(kind),req).await;}
    loop {
        match rx.recv().await.ok_or("AIR response channel closed")? {
            Event::Closed(route,epoch)=>{
                if active.get(&route).is_some_and(|(current,_)|*current==epoch) {return Err("AIR transport closed; reconnect".into());}
            }
            Event::Response(Route::Catalog(kind),epoch,response)=>{
                if !active.get(&Route::Catalog(kind)).is_some_and(|(current,_)|*current==epoch) {continue;}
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
                        start_request(&mut tasks,&mut active,&mut generation,&client,&tx,Route::Room(id),req).await;
                    }
                }
                for (kind,req) in air.requests() {start_request(&mut tasks,&mut active,&mut generation,&client,&tx,Route::Catalog(kind),req).await;}
            }
            Event::Response(Route::Room(id),epoch,response)=>{
                if !active.get(&Route::Room(id)).is_some_and(|(current,_)|*current==epoch) {continue;}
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
                if let Some(req)=instance.request() {start_request(&mut tasks,&mut active,&mut generation,&client,&tx,Route::Room(id),req).await;}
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
fn queued(dir:&Path)->Result<Vec<Notice>> {
    let mut notices=Vec::new();
    for entry in fs::read_dir(queue_dir(dir)?)? {
        let entry=entry?;
        let Some(name)=entry.file_name().to_str().map(str::to_owned) else {continue};
        let Some(id)=name.strip_suffix(".json") else {continue};
        if id.len()!=64 || hex::decode(id).is_err(){continue;}
        let bytes=match identity::read_private(&entry.path()) {
            Ok(v)=>v,
            Err(err) if err.downcast_ref::<io::Error>().is_some_and(|e|e.kind()==io::ErrorKind::NotFound)=>continue,
            Err(err)=>return Err(err),
        };
        let notice:Notice=serde_json::from_slice(&bytes)?;
        if notice.id!=id {return Err("queue record ID does not match filename".into());}
        notices.push(notice);
    }
    notices.sort_by_key(|n|(n.timestamp_ns,n.id.clone()));
    Ok(notices)
}
pub fn pending(dir:&Path,limit:usize)->Result<()> {
    let entries=queued(dir)?;
    println!("{}",serde_json::to_string(&entries.into_iter().take(limit.clamp(1,100)).collect::<Vec<_>>())?);
    Ok(())
}
pub fn pending_count(dir:&Path)->Result<()> {
    let entries=queued(dir)?;
    println!("{}",serde_json::json!({"pending":entries.len(),"priority":entries.iter().filter(|n|n.priority).count()}));
    Ok(())
}
pub fn acknowledge(dir:&Path,ids:&[String])->Result<()> {
    if ids.iter().any(|id|id.len()!=64||hex::decode(id).is_err()){return Err("invalid message id".into());}
    let q=queue_dir(dir)?;
    for id in ids {
        match fs::remove_file(q.join(format!("{id}.json"))) {
            Ok(())=>{},
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {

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
        let q=queued(&dir).unwrap();
        assert_eq!(q.len(),1);
        assert_eq!(q[0].id,id_string(msg));
        assert!(q[0].text.contains("synthetic") && q[0].priority);
        acknowledge(&dir,&[id_string(msg)]).unwrap();
        d.settle(me,&root,&room).unwrap();
        assert!(queued(&dir).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
