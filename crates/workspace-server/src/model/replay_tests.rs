use super::*;
use axum::http::HeaderMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::TcpListener;

fn chat(prompt: &str) -> Value {
    json!({"tab":"notes", "messages":[{"role":"user", "text":prompt}]})
}

fn payload(body: Value) -> Value {
    chat_payload(
        serde_json::from_value(body).unwrap(),
        "fixture",
        None,
        false,
        false,
    )
    .unwrap()
}

#[test]
fn replay_drops_oldest_complete_pairs_without_trimming_current_text_or_image() {
    let mut body = chat("C 🙂");
    let png = STANDARD.encode(PNG);
    body["messages"][0]["png"] = json!(png);
    body["history"] =
        json!((0..4)
        .map(|i| json!({"user":format!("{i}{}", "🙂".repeat(400)), "assistant":"é".repeat(600)}))
        .collect::<Vec<_>>());
    let request = payload(body);
    let input = request["input"].as_array().unwrap();
    assert_eq!(input.len(), 7);
    for (i, pair) in input[..6].chunks_exact(2).enumerate() {
        assert_eq!(pair[0]["role"], "user");
        assert_eq!(pair[1]["role"], "assistant");
        assert_eq!(pair[0]["content"].as_str().unwrap().len(), 1021);
        assert_eq!(
            pair[0]["content"].as_str().unwrap().as_bytes()[0],
            b'1' + i as u8
        );
        assert_eq!(pair[1]["content"].as_str().unwrap().len(), 1024);
    }
    assert_eq!(input[6]["content"][0]["text"], "C 🙂");
    assert_eq!(
        input[6]["content"][1]["image_url"],
        format!("data:image/png;base64,{png}")
    );
    assert!(!request["instructions"].as_str().unwrap().contains('🙂'));
}

#[test]
fn legacy_unscoped_messages_do_not_reach_provider() {
    let body = json!({"tab":"notes", "messages":[
        {"role":"user", "text":"legacy prompt"},
        {"role":"assistant", "text":"legacy reply"},
        {"role":"user", "text":"current"},
    ]});
    assert_eq!(
        payload(body)["input"],
        json!([{"role":"user", "content":"current"}])
    );
}

#[tokio::test]
async fn stateless_workers_receive_the_same_replay_on_key_rotation_and_retry() -> StartupResult<()>
{
    const OPTIONS: &str = "Pick A for tea, B for coffee, or C for water.";
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = Url::parse(&format!("http://{}/", listener.local_addr()?))?;
    let call = Arc::new(AtomicUsize::new(0));
    let router = Router::new().route(
        "/responses",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let attempt = call.fetch_add(1, Ordering::Relaxed);
            async move {
                assert_eq!(body["store"], false);
                assert!(body.get("previous_response_id").is_none());
                assert_eq!(
                    headers["authorization"],
                    if attempt == 3 {
                        "Bearer key-b"
                    } else {
                        "Bearer key-a"
                    }
                );
                if attempt == 0 {
                    assert_eq!(
                        body["input"],
                        json!([{"role":"user", "content":"List drinks"}])
                    );
                    return (StatusCode::OK, OPTIONS);
                }
                // A fresh worker knows C only when the preceding reply is in the assistant role.
                assert_eq!(
                    body["input"],
                    json!([
                        {"role":"user", "content":"List drinks"},
                        {"role":"assistant", "content":OPTIONS},
                        {"role":"user", "content":"C"},
                    ])
                );
                if attempt == 1 {
                    (StatusCode::TOO_MANY_REQUESTS, "retry")
                } else {
                    (StatusCode::OK, "water")
                }
            }
        }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let http = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    let mut provider = Provider::new(
        "https://fixture.invalid/".into(),
        "key-a".into(),
        "fixture".into(),
        10,
    )?;
    provider.base = base;
    let first = response_request(&provider, &http, &payload(chat("List drinks")))
        .map_err(|error| error.1)?
        .send()
        .await?;
    assert_eq!(first.status(), StatusCode::OK);
    let reply = first.text().await?;
    let mut body = chat("C");
    body["history"] = json!([{"user":"List drinks", "assistant":reply}]);
    let frozen = payload(body);
    let limited = send(response_request(&provider, &http, &frozen).map_err(|error| error.1)?)
        .await
        .unwrap_err();
    assert_eq!(limited, "model_rate_limit");
    for key in ["key-a", "key-b"] {
        provider.key = key.into();
        let response = response_request(&provider, &http, &frozen)
            .map_err(|error| error.1)?
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.text().await?, "water");
    }
    task.abort();
    Ok(())
}
