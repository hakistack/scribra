//! The [`context!`](crate::context) macro.

/// Builds an object [`Value`](crate::Value) with JSON-like syntax.
///
/// Keys are identifiers or string literals; values are Rust expressions
/// convertible into a `Value`, nested `{ ... }` objects or `[ ... ]` arrays.
///
/// ```
/// use scribra::{context, Template};
///
/// let model = context! {
///     user: { name: "Ada", "favorite color": "green" },
///     items: [1, 2, { id: 3 }],
///     total: 40 + 2,
/// };
/// let out = Template::parse("{{ user.name }} {{ items.size }} {{ total }}")?.render_value(&model)?;
/// assert_eq!(out, "Ada 3 42");
/// # Ok::<(), scribra::Error>(())
/// ```
#[macro_export]
macro_rules! context {
    (@obj $o:ident) => {};
    (@obj $o:ident $key:ident : { $($inner:tt)* } $(, $($rest:tt)*)?) => {
        $o.insert(stringify!($key), $crate::context!({ $($inner)* } @nested));
        $( $crate::context!(@obj $o $($rest)*); )?
    };
    (@obj $o:ident $key:literal : { $($inner:tt)* } $(, $($rest:tt)*)?) => {
        $o.insert($key, $crate::context!({ $($inner)* } @nested));
        $( $crate::context!(@obj $o $($rest)*); )?
    };
    (@obj $o:ident $key:ident : [ $($inner:tt)* ] $(, $($rest:tt)*)?) => {
        $o.insert(stringify!($key), $crate::context!(@arr [] $($inner)*));
        $( $crate::context!(@obj $o $($rest)*); )?
    };
    (@obj $o:ident $key:literal : [ $($inner:tt)* ] $(, $($rest:tt)*)?) => {
        $o.insert($key, $crate::context!(@arr [] $($inner)*));
        $( $crate::context!(@obj $o $($rest)*); )?
    };
    (@obj $o:ident $key:ident : $value:expr $(, $($rest:tt)*)?) => {
        $o.insert(stringify!($key), $crate::Value::from($value));
        $( $crate::context!(@obj $o $($rest)*); )?
    };
    (@obj $o:ident $key:literal : $value:expr $(, $($rest:tt)*)?) => {
        $o.insert($key, $crate::Value::from($value));
        $( $crate::context!(@obj $o $($rest)*); )?
    };

    ({ $($inner:tt)* } @nested) => {
        $crate::context!($($inner)*)
    };

    (@arr [$($done:expr,)*]) => {
        $crate::Value::from(::std::vec![$($done),*] as ::std::vec::Vec<$crate::Value>)
    };
    (@arr [$($done:expr,)*] { $($inner:tt)* } $(, $($rest:tt)*)?) => {
        $crate::context!(@arr [$($done,)* $crate::context!({ $($inner)* } @nested),] $($($rest)*)?)
    };
    (@arr [$($done:expr,)*] [ $($inner:tt)* ] $(, $($rest:tt)*)?) => {
        $crate::context!(@arr [$($done,)* $crate::context!(@arr [] $($inner)*),] $($($rest)*)?)
    };
    (@arr [$($done:expr,)*] $value:expr $(, $($rest:tt)*)?) => {
        $crate::context!(@arr [$($done,)* $crate::Value::from($value),] $($($rest)*)?)
    };

    () => {
        $crate::Value::Object($crate::Object::new())
    };
    ($($body:tt)+) => {{
        let object = $crate::Object::new();
        $crate::context!(@obj object $($body)+);
        $crate::Value::Object(object)
    }};
}
