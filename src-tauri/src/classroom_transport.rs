use std::{sync::OnceLock, time::Duration};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JoinBody {
    install_id: String,
    name: String,
    name_edited: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum StudentDeparture {
    Left,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeaveBody {
    install_id: String,
    token: String,
    state: StudentDeparture,
}

enum StudentRequest<'a> {
    Lookup(&'a str),
    Join(&'a str, JoinBody),
    Leave(&'a str, LeaveBody),
}

fn is_room_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn student_request<'a>(
    method: &str,
    path: &'a str,
    body: Option<Value>,
) -> Option<StudentRequest<'a>> {
    if method == "GET" && body.is_none() {
        let code = path.strip_prefix("/rooms/lookup?code=")?;
        let valid = code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_alphanumeric());
        return valid.then_some(StudentRequest::Lookup(code));
    }
    if method != "POST" {
        return None;
    }
    let (id, action) = path.strip_prefix("/rooms/")?.split_once('/')?;
    if !is_room_id(id) {
        return None;
    }
    match action {
        "join" => Some(StudentRequest::Join(
            id,
            serde_json::from_value(body?).ok()?,
        )),
        "checkin" => Some(StudentRequest::Leave(
            id,
            serde_json::from_value(body?).ok()?,
        )),
        _ => None,
    }
}

async fn read_response(request: reqwest::RequestBuilder) -> Result<ClassroomResponse, String> {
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
    method: String,
    path: String,
    body: Option<Value>,
) -> Result<ClassroomResponse, String> {
    let request = student_request(&method, &path, body).ok_or("invalid classroom request")?;
    let client = client()?;
    let base = base_url();
    let request = match request {
        StudentRequest::Lookup(code) => client
            .get(format!("{base}/rooms/lookup"))
            .query(&[("code", code)]),
        StudentRequest::Join(id, body) => {
            client.post(format!("{base}/rooms/{id}/join")).json(&body)
        }
        StudentRequest::Leave(id, body) => client
            .post(format!("{base}/rooms/{id}/checkin"))
            .json(&body),
    };
    read_response(request).await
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
    use serde_json::json;

    const ROOM_ID: &str = "c860af9b-ddae-4023-92bb-11a167364641";

    #[test]
    fn frontend_can_only_call_student_room_operations() {
        assert!(matches!(
            student_request("GET", "/rooms/lookup?code=ABC234", None),
            Some(StudentRequest::Lookup("ABC234"))
        ));
        assert!(matches!(
            student_request(
                "POST",
                &format!("/rooms/{ROOM_ID}/join"),
                Some(json!({ "installId": "install", "name": "Amira", "nameEdited": true }))
            ),
            Some(StudentRequest::Join(ROOM_ID, _))
        ));

        for path in [
            "//other.invalid/rooms/lookup?code=ABC234",
            "/rooms/lookup?code=ABC234&extra=1",
            "/rooms/lookup?code=ABC%32%33%34",
            "/%2e%2e/rooms/lookup?code=ABC234",
            "/rooms/%2e%2e/join",
            "/rooms/c860af9b-ddae-4023-92bb-11a167364641/roster",
            "/rooms/c860af9b-ddae-4023-92bb-11a167364641/end",
            "/rooms",
        ] {
            assert!(student_request("GET", path, None).is_none(), "{path}");
            assert!(
                student_request(
                    "POST",
                    path,
                    Some(json!({ "installId": "install", "name": "Amira", "nameEdited": true }))
                )
                .is_none(),
                "{path}"
            );
        }
    }

    #[test]
    fn student_departure_carries_no_activity_fields() {
        let path = format!("/rooms/{ROOM_ID}/checkin");
        let departure =
            json!({ "installId": "install", "token": "student-token", "state": "left" });
        let Some(StudentRequest::Leave(ROOM_ID, parsed)) =
            student_request("POST", &path, Some(departure.clone()))
        else {
            panic!("expected a student departure");
        };
        assert_eq!(serde_json::to_value(parsed).unwrap(), departure);
        assert!(student_request(
            "POST",
            &path,
            Some(json!({ "installId": "install", "token": "student-token", "state": "on" }))
        )
        .is_none());
        assert!(student_request("POST", &path, Some(json!({ "installId": "install", "token": "student-token", "state": "left", "url": "https://example.test" }))).is_none());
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
