// Generated from CHK (BSD-3-Clause), pinned db55876984ed100cbfb975838a7d50e6a7e7b2ac.
// Reproduce with scripts/generate-wire.py; see licenses/CHK-BSD-3-Clause.txt.
// Keep media bytes opaque: no image decoding, media downloads, or UI dependencies.
use air::{Contract, Id, Metadata, Name};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{collections::BTreeSet, hash::{Hash, Hasher}};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media(Vec<u8>);
impl Serialize for Media {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}
impl<'de> Deserialize<'de> for Media {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<u8>::deserialize(deserializer).map(Self)
    }
}
impl Hash for Media {
    fn hash<H: Hasher>(&self, state: &mut H) {self.0.as_slice().hash(state);}
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MessageContent {
    Text(String), Media(Id), MemberAdded(Name), MemberLeft(Name),
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Message {
    pub body: MessageContent,
    pub author: Name,
    pub timestamp: u64,
    pub hidden_from: Vec<Name>,
    pub id: Id,
}
#[derive(Debug, Clone, Hash, Serialize, Deserialize)]
pub enum ChatRoomAction {
    Send(Id, MessageContent), DeleteMessage(Id),
    CreateGroup, RenameGroup(String), SetGroupPhoto(Option<Media>),
    AddMember(Name), LeaveGroup, Respond(bool),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct GroupDetails {
    pub name: String,
    pub photo: Option<Media>,
}
impl Default for GroupDetails {
    fn default() -> GroupDetails {GroupDetails {name: "Group message".into(), photo: None}}
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChatRoom {
    pub members: Vec<Name>,
    pub messages: Vec<Message>,
    pub id: Id,
    pub group: Option<GroupDetails>,
    pub previous: Vec<Id>,
    pub left: Option<Name>,
    accepted: Option<bool>,
}
impl Contract for ChatRoom {
    type Message = ChatRoomAction;
    type Init = (Id, Option<GroupDetails>, Vec<Name>, Vec<Id>);
    type Result = Option<Id>;

    fn id() -> Id {Id::hash("ChatRoom.v3")}
    fn init((id, group, mut members, previous): (Id, Option<GroupDetails>, Vec<Name>, Vec<Id>), metadata: Metadata) -> ChatRoom {
        if !members.contains(&metadata.signer) {members.insert(0, metadata.signer);}
        let mut seen = BTreeSet::new();
        members.retain(|n| seen.insert(*n));
        ChatRoom {members, messages: Vec::new(), id, group, previous, left: None, accepted: None}
    }
    fn apply(&mut self, message: ChatRoomAction, metadata: Metadata) -> Option<Id> {
        if self.left.is_some() || !self.members.contains(&metadata.signer) {return None;}
        match message {
            ChatRoomAction::Respond(v) if self.group.is_none() && self.members.len() == 2
                && self.members[1] == metadata.signer => self.accepted = Some(v),
            ChatRoomAction::Send(_, MessageContent::MemberAdded(_) | MessageContent::MemberLeft(_)) => {}
            ChatRoomAction::Send(id, body) => {
                let id = Id::hash(&(metadata.signer, id));
                self.messages.push(Message {
                    author: metadata.signer, timestamp: metadata.timestamp, body, id,
                    hidden_from: Vec::new(),
                });
                return Some(id);
            }
            ChatRoomAction::DeleteMessage(id) => {
                if let Some(i) = self.messages.iter().position(|m| m.id == id)
                    && !matches!(self.messages[i].body, MessageContent::MemberAdded(_) | MessageContent::MemberLeft(_))
                {
                    if self.messages[i].author == metadata.signer {self.messages.remove(i);}
                    else if !self.messages[i].hidden_from.contains(&metadata.signer) {
                        self.messages[i].hidden_from.push(metadata.signer);
                    }
                }
            }
            ChatRoomAction::CreateGroup if self.members.len() == 1 && self.messages.is_empty() => {
                self.group.get_or_insert_with(GroupDetails::default);
            }
            ChatRoomAction::RenameGroup(n) => if let Some(g) = &mut self.group {g.name = n;},
            ChatRoomAction::SetGroupPhoto(p) => if let Some(g) = &mut self.group {g.photo = p;},
            ChatRoomAction::AddMember(r) if (self.group.is_some() || self.members.len() == 1)
                && !self.members.contains(&r) => {
                self.members.push(r);
                if self.group.is_some() {
                    self.append_system(MessageContent::MemberAdded(r), metadata);
                }
            }
            ChatRoomAction::LeaveGroup if self.group.is_some() => {
                self.members.retain(|n| *n != metadata.signer);
                self.left = Some(metadata.signer);
                self.append_system(MessageContent::MemberLeft(metadata.signer), metadata);
            }
            _ => {}
        }
        None
    }
}
impl ChatRoom {
    fn append_system(&mut self, body: MessageContent, metadata: Metadata) {
        let id = Id::hash(&("GroupNotice.v1", self.id, metadata.signer, metadata.timestamp, &body, self.messages.len()));
        self.messages.push(Message {
            author: metadata.signer, timestamp: metadata.timestamp,
            body, id, hidden_from: Vec::new(),
        });
    }
}
