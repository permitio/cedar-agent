use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};

use rocket::serde::json::serde_json::{from_str, Error};
use tracing::subscriber::DefaultGuard;

use crate::store::TestResult;
use cedar_agent::schemas::data::Entities;
use cedar_agent::schemas::policies::Policy;
use cedar_agent::schemas::schema::Schema;

/// The log lines of the thread that records them.
#[derive(Clone, Default)]
pub(crate) struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    /// Record the lines of this thread until the guard is dropped.
    pub(crate) fn record() -> (Self, DefaultGuard) {
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }

    pub(crate) fn take(&self) -> TestResult<String> {
        let mut bytes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(String::from_utf8(std::mem::take(&mut *bytes))?)
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn parse_error_policy() -> Policy {
    Policy {
        id: "error".to_string(),
        content: "error".to_string(),
    }
}

pub(crate) fn approve_all_policy(id: Option<String>) -> Policy {
    let id = id.unwrap_or_else(|| "test".to_string());
    Policy {
        id,
        content: "permit(principal,action,resource);".to_string(),
    }
}

pub(crate) fn approve_admin_policy(id: Option<String>) -> Policy {
    let id = id.unwrap_or_else(|| "test".to_string());
    Policy {
        id,
        content: "permit(principal == User::\"admin@domain.com\",action,resource);".to_string(),
    }
}

pub(crate) fn schema_valid_policy(id: Option<String>) -> Policy {
    let id = id.unwrap_or_else(|| "test".to_string());
    Policy {
        id,
        content:
            "permit(principal in Role::\"Editor\",action,resource == ResourceType::\"document\");"
                .to_string(),
    }
}

pub(crate) fn schema_invalid_policy(id: Option<String>) -> Policy {
    let id = id.unwrap_or_else(|| "test".to_string());
    Policy {
        id,
        content: "permit(principal in Role::\"Editor\",action,resource == Document::\"document\");"
            .to_string(),
    }
}

const ENTITIES_JSON: &str = r#"
    [
      {
        "attrs": {
          "confidenceScore": {
            "__extn": {
              "arg": "33.57",
              "fn": "decimal"
            }
          },
          "department": "HardwareEngineering",
          "homeIp": {
            "__extn": {
              "arg": "222.222.222.7",
              "fn": "ip"
            }
          },
          "jobLevel": 5
        },
        "parents": [
          {
            "id": "Editor",
            "type": "Role"
          }
        ],
        "uid": {
          "id": "editor-1@domain.com",
          "type": "User"
        }
      },
      {
        "attrs": {},
        "parents": [],
        "uid": {
          "id": "document:delete",
          "type": "Action"
        }
      },
      {
        "attrs": {},
        "parents": [
          {
            "id": "document:update",
            "type": "Action"
          }
        ],
        "uid": {
          "id": "document:create",
          "type": "Action"
        }
      },
      {
        "attrs": {},
        "parents": [],
        "uid": {
          "id": "document",
          "type": "ResourceType"
        }
      },
      {
        "attrs": {},
        "parents": [
          {
            "id": "document:delete",
            "type": "Action"
          }
        ],
        "uid": {
          "id": "document:update",
          "type": "Action"
        }
      },
      {
        "attrs": {},
        "parents": [
          {
            "id": "document:get",
            "type": "Action"
          }
        ],
        "uid": {
          "id": "document:list",
          "type": "Action"
        }
      },
      {
        "attrs": {},
        "parents": [],
        "uid": {
          "id": "document:get",
          "type": "Action"
        }
      },
      {
        "attrs": {},
        "parents": [],
        "uid": {
          "id": "Editor",
          "type": "Role"
        }
      }
    ]
    "#;

pub(crate) fn entities() -> Result<Entities, Error> {
    from_str(ENTITIES_JSON)
}

pub(crate) fn parse_error_entities() -> Result<Entities, Error> {
    let entities_json = r#"
    [
      {
        "id": "error"
      }
    ]
    "#;
    from_str(entities_json)
}

const SCHEMA_JSON: &str = r#"
{
      "": {
        "entityTypes": {
          "User": {
            "shape": {
              "type": "Record",
              "attributes": {
                "confidenceScore": {
                  "type": "Extension",
                  "name": "decimal"
                },
                "department": {
                  "type": "String"
                },
                "homeIp": {
                  "type": "Extension",
                  "name": "ipaddr"
                },
                "jobLevel": {
                  "type": "Long"
                }
              }
            },
            "memberOfTypes": [
              "Role"
            ]
          },
          "Role": {
            "shape": {
              "type": "Record",
              "attributes": {}
            }
          },
          "ResourceType": {
            "shape": {
              "type": "Record",
              "attributes": {}
            }
          }
        },
        "actions": {
          "document:get": {
            "appliesTo": {
              "principalTypes": [
                "User",
                "Role"
              ],
              "resourceTypes": [
                "ResourceType"
              ]
            }
          },
          "document:create": {
            "memberOf": [
              {
                "id": "document:update"
              }
            ],
            "appliesTo": {
              "principalTypes": [
                "User",
                "Role"
              ],
              "resourceTypes": [
                "ResourceType"
              ]
            }
          },
          "document:delete": {
            "appliesTo": {
              "principalTypes": [
                "User",
                "Role"
              ],
              "resourceTypes": [
                "ResourceType"
              ]
            }
          },
          "document:update": {
            "memberOf": [
              {
                "id": "document:delete"
              }
            ],
            "appliesTo": {
              "principalTypes": [
                "User",
                "Role"
              ],
              "resourceTypes": [
                "ResourceType"
              ]
            }
          },
          "document:list": {
            "memberOf": [
              {
                "id": "document:get"
              }
            ],
            "appliesTo": {
              "principalTypes": [
                "User",
                "Role"
              ],
              "resourceTypes": [
                "ResourceType"
              ]
            }
          }
        }
      }
    }
    "#;

pub(crate) fn schema() -> Result<Schema, Error> {
    from_str(SCHEMA_JSON)
}

pub(crate) fn parse_error_schema() -> Result<Schema, Error> {
    let schema_json = r#"
    {
      "namespace": "error"
    }
    "#;
    from_str(schema_json)
}
