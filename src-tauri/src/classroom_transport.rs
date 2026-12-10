use std::{sync::OnceLock, time::Duration};

use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const SERVICE_URL: &str = "https://apis.digitalhabits.org/classroom";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

fn base_url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(raw) = std::env::var("DH_CLASSROOM_URL") {
        let url = raw.trim().trim_end_matches('/');
        if let Ok(parsed) = reqwest::Url::parse(url) {
            if matches!(parsed.scheme(), "http" | "https")
                && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none()
            {
                return url.to_owned();
            }
        }
    }
    SERVICE_URL.to_owned()
}

fn client() -> Result<&'static Client, String> {
    static HTTP: OnceLock<Result<Client, reqwest::Error>> = OnceLock::new();
    HTTP.get_or_init(|| {
        Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("dh-blocker/", env!("CARGO_PKG_VERSION")))
            .build()
    })
    .as_ref()
    .map_err(|_| "http client unavailable".to_owned())
}

#[derive(Serialize)]
pub(crate) struct ClassroomResponse {
    pub status: u16,
    pub body: Value,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum StudentRequest {
    Lookup {
        code: String,
    },
    Join {
        room_id: String,
        install_id: String,
        name: String,
        name_edited: bool,
    },
    Depart {
        room_id: String,
        install_id: String,
        token: String,
    },
}

fn is_room_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn build_request(
    client: &Client,
    base: &str,
    request: StudentRequest,
) -> Result<RequestBuilder, String> {
    match request {
        StudentRequest::Lookup { code }
            if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
        {
            Ok(client
                .get(format!("{base}/rooms/lookup"))
                .query(&[("code", code)]))
        }
        StudentRequest::Join {
            room_id,
            install_id,
            name,
            name_edited,
        } if is_room_id(&room_id) => {
            Ok(client
                .post(format!("{base}/rooms/{room_id}/join"))
                .json(&json!({
                    "installId": install_id,
                    "name": name,
                    "nameEdited": name_edited,
                })))
        }
        StudentRequest::Depart {
            room_id,
            install_id,
            token,
        } if is_room_id(&room_id) => Ok(client
            .post(format!("{base}/rooms/{room_id}/checkin"))
            .json(&json!({
                "installId": install_id,
                "token": token,
                "state": "left",
            }))),
        _ => Err("invalid classroom request".to_owned()),
    }
}

async fn read_response(request: RequestBuilder) -> Result<ClassroomResponse, String> {
    let mut response = request.send().await.map_err(|_| "offline".to_owned())?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "offline".to_owned())? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err("room response too large".to_owned());
        }
        bytes.extend_from_slice(&chunk);
    }
    // Error pages from a gateway can be HTML. Preserve the status and let
    // the caller distinguish a missing room from a failed request.
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok(ClassroomResponse { status, body })
}

/// Student operations under the fixed classroom origin. Callers cannot
/// supply arbitrary routes, fields, or teacher credentials.
#[tauri::command]
pub(crate) async fn classroom_request(
    request: StudentRequest,
) -> Result<ClassroomResponse, String> {
    read_response(build_request(client()?, &base_url(), request)?).await
}

/// The periodic check-in. Not reachable from the frontend: only the loop in
/// classroom_checkin.rs sends it, with the credentials of the stored room.
pub(crate) async fn checkin(
    room_id: &str,
    install_id: &str,
    token: &str,
    state: &str,
    version: u64,
) -> Result<ClassroomResponse, String> {
    if !is_room_id(room_id) {
        return Err("invalid classroom request".to_owned());
    }
    read_response(
        client()?
            .post(format!("{}/rooms/{room_id}/checkin", base_url()))
            .json(&json!({ "installId": install_id, "token": token, "state": state, "version": version })),
    )
    .await
}

fn tidy_name(raw: &str) -> String {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    name.chars().take(60).collect()
}

fn tidy_host_name(raw: &str) -> String {
    let host = raw.trim();
    let host = host.strip_suffix(".local").unwrap_or(host);
    tidy_name(&host.replace('-', " "))
}

#[cfg(target_os = "macos")]
fn account_full_name() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/id")
        .arg("-F")
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(target_os = "windows")]
fn account_full_name() -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};

    let mut size = 256;
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer contains `size` UTF-16 units and outlives the call.
    let ok = unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(buffer.as_mut_ptr())), &mut size) };
    ok.then(|| String::from_utf16_lossy(&buffer[..(size as usize).min(buffer.len())]))
}

/// Suggest a name locally. Only the name confirmed on the join screen is
/// sent by the join request.
#[tauri::command]
pub(crate) fn classroom_suggested_name() -> String {
    if let Some(name) = account_full_name()
        .map(|name| tidy_name(&name))
        .filter(|name| !name.is_empty())
    {
        return name;
    }
    sysinfo::System::host_name()
        .map(|host| tidy_host_name(&host))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOM_ID: &str = "c860af9b-ddae-4023-92bb-11a167364641";

    #[test]
    fn student_actions_match_the_service_routes_and_payloads() {
        let client = Client::new();
        let lookup =
            serde_json::from_value(json!({ "action": "lookup", "code": "ABC234" })).unwrap();
        let lookup = build_request(&client, SERVICE_URL, lookup)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(lookup.method(), reqwest::Method::GET);
        assert_eq!(
            lookup.url().as_str(),
            format!("{SERVICE_URL}/rooms/lookup?code=ABC234")
        );
        assert!(lookup.body().is_none());

        for (input, route, body) in [
            (
                json!({ "action": "join", "roomId": ROOM_ID, "installId": "install", "name": "Amira", "nameEdited": true }),
                "join",
                json!({ "installId": "install", "name": "Amira", "nameEdited": true }),
            ),
            (
                json!({ "action": "depart", "roomId": ROOM_ID, "installId": "install", "token": "student-token" }),
                "checkin",
                json!({ "installId": "install", "token": "student-token", "state": "left" }),
            ),
        ] {
            let request = serde_json::from_value(input).unwrap();
            let request = build_request(&client, SERVICE_URL, request)
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(request.method(), reqwest::Method::POST);
            assert_eq!(
                request.url().as_str(),
                format!("{SERVICE_URL}/rooms/{ROOM_ID}/{route}")
            );
            let sent: Value =
                serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(sent, body);
        }
    }

    #[test]
    fn student_actions_reject_other_routes_and_fields() {
        for input in [
            json!({ "action": "roster", "roomId": ROOM_ID }),
            json!({ "action": "lookup", "code": "ABC234", "path": "/rooms" }),
            json!({ "action": "join", "roomId": ROOM_ID, "installId": "install", "name": "Amira", "nameEdited": true, "teacherKey": "key" }),
            json!({ "action": "depart", "roomId": ROOM_ID, "installId": "install", "token": "student-token", "state": "on" }),
            json!({ "action": "depart", "roomId": ROOM_ID, "installId": "install", "token": "student-token", "url": "https://example.test" }),
        ] {
            assert!(
                serde_json::from_value::<StudentRequest>(input.clone()).is_err(),
                "{input}"
            );
        }

        let client = Client::new();
        for input in [
            json!({ "action": "lookup", "code": "ABC234&extra=1" }),
            json!({ "action": "join", "roomId": "%2e%2e", "installId": "install", "name": "Amira", "nameEdited": true }),
        ] {
            let request = serde_json::from_value(input).unwrap();
            assert!(build_request(&client, SERVICE_URL, request).is_err());
        }
    }

    #[test]
    fn suggested_names_stay_local_and_are_tidied_for_display() {
        assert_eq!(tidy_name("  Amira   Hassan \n"), "Amira Hassan");
        assert_eq!(
            tidy_host_name("Amiras-MacBook-Air.local"),
            "Amiras MacBook Air"
        );
        assert_eq!(tidy_name(&"x".repeat(70)).len(), 60);
    }
}
