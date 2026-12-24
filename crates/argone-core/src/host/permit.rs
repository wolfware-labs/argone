pub struct Permit;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    Unavailable,
}
