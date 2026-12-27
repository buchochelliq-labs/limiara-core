//! Who a record's Call button dials (ADR 0041 §8).
//!
//! A plugin says, for one of its objects, which numbers are tried and whose
//! each is (`plugin_contract::calls`). The record's page and the `next`
//! card that shows the record are answered from that one declaration, read
//! as the member: a number they may not read is passed over, and never told
//! apart from one that is not there.

use crate::record_paths::Reads;
use crate::service::ObjectService;
use crate::ObjectError;
use plugin_contract::calls::CallNumberDecl;
use plugin_contract::Manifest;
use serde::Serialize;

/// The number a record is called at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecordCall {
    /// A leading `+` and digits.
    pub number: String,
    /// Whose it is, when the member may read a name that goes with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The numbers one of `plugins` declares for its object `api_name`; `None`
/// for an object none of them declares any for.
pub fn declared_numbers<'a>(
    plugins: &[&'a Manifest],
    api_name: &str,
) -> Option<&'a [CallNumberDecl]> {
    let (plugin, name) = api_name.split_once(':')?;
    plugins
        .iter()
        .find(|manifest| manifest.id == plugin)?
        .record_calls
        .iter()
        .find(|decl| decl.object == name)
        .map(|decl| decl.numbers.as_slice())
}

impl ObjectService {
    /// Who the record is called at, by the `numbers` declared for its
    /// object; `None` when the member can read no number. `NotFound` for a
    /// record they cannot read.
    pub async fn record_call(
        &self,
        numbers: &[CallNumberDecl],
        api_name: &str,
        public_id: &str,
    ) -> Result<Option<RecordCall>, ObjectError> {
        let mut reads = Reads::default();
        let record = self
            .readable(&mut reads, api_name, public_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        self.first_call(&mut reads, &record, numbers).await
    }
}
