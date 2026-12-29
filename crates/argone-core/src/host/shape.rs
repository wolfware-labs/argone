//! Types that the host can pass between modules.

use super::refusal::Refusal;
use argone_abi::LABEL_BYTES;
use wasmtime::component::Type;

const REFUSALS: [(&str, Refusal); 9] = [
    ("busy", Refusal::Busy),
    ("too-large", Refusal::TooLarge),
    ("unavailable", Refusal::Unavailable),
    ("not-allowed", Refusal::NotAllowed),
    ("different-type", Refusal::DifferentType),
    ("unsupported-type", Refusal::UnsupportedType),
    ("interrupted", Refusal::Interrupted),
    ("answer-lost", Refusal::AnswerLost),
    ("withheld", Refusal::Withheld),
];

pub(super) fn is_refusal(ty: &Type) -> bool {
    matches!(ty, Type::Enum(cases) if cases.names().eq(REFUSALS.iter().map(|&(name, _)| name)))
}

pub(super) fn is_stream(ty: &Type) -> bool {
    let Type::Tuple(pair) = ty else {
        return false;
    };
    let mut parts = pair.types();
    let (Some(Type::Stream(bytes)), Some(Type::Future(done)), None) =
        (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some(Type::Result(result)) = done.ty() else {
        return false;
    };
    matches!(bytes.ty(), Some(Type::U8))
        && result.ok().is_none()
        && result.err().as_ref().is_some_and(is_refusal)
}

fn check_name(name: &str) -> Result<(), String> {
    if name.len() > LABEL_BYTES {
        return Err(format!(
            "uses a name longer than {LABEL_BYTES} bytes: {name}"
        ));
    }
    Ok(())
}

pub(super) fn check_type(ty: Type) -> Result<(), String> {
    let unsupported = |name: &str| {
        Err(format!(
            "uses a type that cannot cross between modules: {name}"
        ))
    };
    match ty {
        Type::Bool
        | Type::U32
        | Type::U64
        | Type::S32
        | Type::S64
        | Type::Float64
        | Type::String => Ok(()),
        Type::List(list) => match list.ty() {
            Type::U8 => unsupported("list<u8>"),
            element => check_type(element),
        },
        Type::Option(option) => check_type(option.ty()),
        Type::Record(record) => record.fields().try_for_each(|field| {
            check_name(field.name)?;
            check_type(field.ty)
        }),
        Type::Enum(cases) => cases.names().try_for_each(check_name),
        Type::Variant(variant) => variant.cases().try_for_each(|case| {
            check_name(case.name)?;
            if let Some(payload) = case.ty {
                check_type(payload)?;
            }
            Ok(())
        }),
        Type::Result(result) => result
            .ok()
            .into_iter()
            .chain(result.err())
            .try_for_each(check_type),
        Type::Tuple(_) if is_stream(&ty) => Err("uses a byte stream inside another type".into()),
        Type::Tuple(_) => unsupported("tuple"),
        Type::U8 => unsupported("u8"),
        Type::S8 => unsupported("s8"),
        Type::U16 => unsupported("u16"),
        Type::S16 => unsupported("s16"),
        Type::Float32 => unsupported("f32"),
        Type::Char => unsupported("char"),
        Type::Map(_) => unsupported("map"),
        Type::Flags(_) => unsupported("flags"),
        Type::Own(_) => unsupported("own"),
        Type::Borrow(_) => unsupported("borrow"),
        Type::Future(_) => unsupported("future"),
        Type::Stream(_) => unsupported("stream"),
        Type::ErrorContext => unsupported("error-context"),
        Type::FixedLengthList(_) => unsupported("fixed-length list"),
    }
}

#[cfg(test)]
mod tests {
    use super::{REFUSALS, check_name};
    use crate::host::{engine, tests::support::guest};
    use wasmtime::component::types::ComponentItem;
    use wasmtime::component::{Component, Type};

    #[test]
    fn the_refusals_match_the_core_interface_in_order() {
        let engine = engine().unwrap();
        let engine = engine.wasmtime();
        let component = Component::from_binary(engine, &guest("contracts")).unwrap();
        let ty = component.component_type();
        let contracts = ty
            .get_import(engine, "argone:core/contracts@0.1.0")
            .unwrap();
        let ComponentItem::ComponentInstance(interface) = contracts.ty else {
            panic!("expected the contracts interface");
        };
        let refusal = interface.get_export(engine, "refusal").unwrap();
        let ComponentItem::Type(Type::Enum(cases)) = refusal.ty else {
            panic!("expected the refusal enum");
        };
        assert_eq!(
            cases.names().collect::<Vec<_>>(),
            REFUSALS.map(|(name, _)| name)
        );
    }

    #[test]
    fn names_are_measured_in_utf8_bytes() {
        let name = "é".repeat(20);
        check_name(&name).unwrap();
        assert!(check_name(&format!("{name}x")).is_err());
    }
}
