"""Generate the headless ChatRoom.v3 contract from the pinned CHK source."""
import hashlib, pathlib, urllib.request
ref="db55876984ed100cbfb975838a7d50e6a7e7b2ac"
source=urllib.request.urlopen(f"https://raw.githubusercontent.com/ramp-stack/chk/{ref}/src/air/messages.rs").read()
assert hashlib.sha256(source).hexdigest()=="19667f36b879917c9b2cb83b0709a2852c8c0199e273c6d98c8997a542323b36"
s=source.decode()
def block(start,end):
    i=s.index(start)
    d=s.rfind("#[derive",0,i)
    return s[d:s.index(end,i)]
prefix='''// Generated from CHK (BSD-3-Clause), pinned db55876984ed100cbfb975838a7d50e6a7e7b2ac.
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

'''
out=prefix+block("pub enum MessageContent","impl MessageContent")+block("pub struct Message {","impl Message {")+block("pub enum ChatRoomAction","impl ChatRoom {")
i=s.index("    fn append_system(")
j=s.index("    fn grouped(",i)
out+='impl ChatRoom {\n'+s[i:j]+'}\n'
(pathlib.Path(__file__).resolve().parents[1]/"src/wire.rs").write_text(out)
