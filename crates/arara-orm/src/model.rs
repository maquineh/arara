use crate::{Decimal, Error, Json, NaiveDateTime, Result, Uuid};

/// Metadados de uma coluna física. Os identificadores são validados antes de montar SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    pub name: &'static str,
    pub kind: Kind,
    pub nullable: bool,
}

pub trait Model: Sized + Send + Sync + 'static {
    const TABLE: &'static str;
    const COLUMNS: &'static [Column];
    const PRIMARY_KEY: usize;
    const GENERATED: bool;
    /// Índice do timestamp anulável que controla a exclusão lógica.
    const SOFT_DELETE: Option<usize> = None;
    #[doc(hidden)]
    const HOOKS: Option<crate::HookSet<Self>> = None;
    fn values(&self) -> Vec<Value>;
    fn from_row(row: &[Value]) -> Result<Self>;
}

pub trait Field: Sized {
    const KIND: Kind;
    const NULLABLE: bool = false;
    fn to_value(&self) -> Value;
    fn from_value(value: &Value) -> Result<Self>;
}

macro_rules! fields {
    ($($variant:ident($ty:ty)),+ $(,)?) => {
        #[derive(Debug,Clone,Copy,PartialEq,Eq)]
        pub enum Kind { $($variant),+ }
        #[derive(Debug,Clone,PartialEq)]
        pub enum Value {Null(Kind),$($variant($ty)),+}
        impl Value {
            pub fn kind(&self)->Kind {
                match self {
                    Self::Null(k)=>*k,
                    $(Self::$variant(_)=>Kind::$variant),+
                }
            }
        }
        $(
            impl From<$ty> for Value { fn from(v:$ty)->Self{Self::$variant(v)} }
            impl Field for $ty {
                const KIND:Kind=Kind::$variant;
                fn to_value(&self)->Value{Value::$variant(self.clone())}
                fn from_value(v:&Value)->Result<Self>{
                    if let Value::$variant(inner)=v {Ok(inner.clone())}else{Err(Error::Decode)}
                }
            }
        )+
    };
}
fields!(
    I64(i64),
    I32(i32),
    Text(String),
    Bool(bool),
    F64(f64),
    Decimal(Decimal),
    Timestamp(NaiveDateTime),
    Bytes(Vec<u8>),
    Uuid(Uuid),
    Json(Json)
);

impl<T: Field> Field for Option<T> {
    const KIND: Kind = T::KIND;
    const NULLABLE: bool = true;
    fn to_value(&self) -> Value {
        self.as_ref().map_or(Value::Null(T::KIND), T::to_value)
    }
    fn from_value(v: &Value) -> Result<Self> {
        match v {
            Value::Null(k) if *k == T::KIND => Ok(None),
            _ => T::from_value(v).map(Some),
        }
    }
}
impl From<&Uuid> for Value {
    fn from(v: &Uuid) -> Self {
        Self::Uuid(*v)
    }
}
impl From<&Json> for Value {
    fn from(v: &Json) -> Self {
        Self::Json(v.clone())
    }
}
impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Self::Text(s.to_owned())
    }
}
impl From<&String> for Value {
    fn from(s: &String) -> Self {
        Self::Text(s.clone())
    }
}
impl<T: Field> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.to_value()
    }
}

/// Comando parametrizado. Usar SQL manual apenas de origem confiável.
/// Os nomes de colunas não são parâmetros. Para consultas de usuário prefira Query.
#[derive(Clone, PartialEq)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Value>,
    pub columns: Vec<Kind>,
    /// INSERT com uma chave i64 devolvida pelo banco.
    pub returning: bool,
}
impl Statement {
    pub fn new(sql: impl Into<String>, params: Vec<Value>, columns: Vec<Kind>) -> Self {
        Self {
            sql: sql.into(),
            params,
            columns,
            returning: false,
        }
    }
}
impl std::fmt::Debug for Statement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Statement")
            .field("sql", &self.sql)
            .field("quantidade_de_parametros", &self.params.len())
            .field("columns", &self.columns)
            .field("returning", &self.returning)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub rows: Vec<Vec<Value>>,
    pub affected: u64,
}
