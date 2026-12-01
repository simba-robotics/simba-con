//! Boot policy for the exact services selected by the robot administrator.
use crate::{
    client::Connection,
    control::{self, Channel, Scope},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    pub boot: String,
    pub active: String,
}

#[derive(Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Request {
    List,
    SetBoot { name: String, enabled: bool },
}

#[derive(Clone)]
pub struct UnitControl(Channel);
impl UnitControl {
    pub async fn attach(connection: &Connection, ticket: &str) -> Result<Self> {
        Ok(Self(
            control::attach(connection, ticket, Scope::Units).await?,
        ))
    }

    pub async fn request(&self, request: &Request) -> Result<Vec<Service>> {
        self.0.request(request).await
    }
}
