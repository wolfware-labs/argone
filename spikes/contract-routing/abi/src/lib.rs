//! Values shared by the core and a native contract provider.

pub trait Caller: Send + Sync {}

pub type ByteStream = Box<dyn Iterator<Item = Vec<u8>> + Send>;

pub enum Value {
    Text(String),
    U32(u32),
    U64(u64),
    List(Vec<Value>),
    Record(Vec<(&'static str, Value)>),
    Stream(ByteStream),
}

pub trait Provider: Send + Sync {
    fn exports(&self, interface: &str, function: &str) -> bool;
    fn call(&self, caller: &dyn Caller, function: &str, args: &[Value]) -> Option<Value>;
}
