//! Values shared by the core and a native contract provider.

pub trait Caller: Send + Sync {}

pub type ByteStream = Box<dyn Iterator<Item = Vec<u8>> + Send>;

pub enum Value {
    Text(String),
    Bytes(Vec<u8>),
    U32(u32),
    U64(u64),
    List(Vec<Value>),
    Record(Vec<(&'static str, Value)>),
    Stream(ByteStream),
}

pub fn request_bytes(args: &[Value]) -> u64 {
    fn payload(value: &Value) -> u64 {
        match value {
            Value::Text(text) => text.len() as u64,
            Value::Bytes(bytes) => bytes.len() as u64,
            Value::List(items) => request_bytes(items),
            Value::Record(fields) => fields.iter().map(|(_, value)| payload(value)).sum(),
            Value::U32(_) | Value::U64(_) | Value::Stream(_) => 0,
        }
    }

    args.iter().map(|value| 8 + payload(value)).sum()
}

pub trait Provider: Send + Sync {
    fn exports(&self, interface: &str, function: &str) -> bool;
    fn call(&self, caller: &dyn Caller, function: &str, args: &[Value]) -> Option<Value>;
}
