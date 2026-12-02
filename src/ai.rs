//! 模型调用。
//!
//! 第一批只做非流式问答，目的在于把通道打通、把错误说成人话；
//! 流式输出与「点停就真停」下一批再做。
//!
//! 不接本地模型：本地模型没接入就直说，不许悄悄换成别的东西。

use crate::secret::Config;

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// 把各种失败翻成人话。流式和非流式共用，保证两处口径一致。
fn humanize_http(code: u16, body: &str) -> String {
    let msg = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| clip(body, 200));
    match code {
        401 | 403 => format!("密钥不对或已失效（{msg}）"),
        402 => format!("账户余额不足（{msg}）"),
        429 => format!("请求太频繁，被限流了（{msg}）"),
        _ => format!("模型服务返回 {code}：{msg}"),
    }
}

/// 流式调用收到的东西。线程一条条发回主线程。
pub enum StreamMsg {
    Delta(String),
    Done,
    Err(String),
}

fn body_of(cfg: &Config, system: &str, user: &str, stream: bool) -> serde_json::Value {
    serde_json::json!({
        "model": cfg.model_or_default(),
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "stream": stream,
    })
}

/// 流式问一次模型。每收到一小段就通过 `tx` 发回；被 `stop` 打断就立刻停手、断开连接。
pub fn ask_stream(
    cfg: &Config,
    key: &str,
    system: &str,
    user: &str,
    tx: std::sync::mpsc::Sender<StreamMsg>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::io::BufRead;
    use std::sync::atomic::Ordering;

    if key.is_empty() {
        let _ = tx.send(StreamMsg::Err(
            "还没设置密钥。点顶栏「设置」把密钥填进去。".into(),
        ));
        return;
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(300))
        .build();
    let resp = agent
        .post(cfg.base_or_default())
        .set("Authorization", &format!("Bearer {key}"))
        .set("Content-Type", "application/json")
        .send_string(&body_of(cfg, system, user, true).to_string());

    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            let _ = tx.send(StreamMsg::Err(humanize_http(code, &body)));
            return;
        }
        Err(e) => {
            let _ = tx.send(StreamMsg::Err(format!("连不上模型服务：{e}")));
            return;
        }
    };

    let reader = std::io::BufReader::new(resp.into_reader());
    for line in reader.lines() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(line) = line else {
            let _ = tx.send(StreamMsg::Err("读流时连接断了".into()));
            return;
        };
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            let _ = tx.send(StreamMsg::Done);
            return;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
            continue;
        };
        if let Some(d) = v["choices"][0]["delta"]["content"].as_str() {
            if !d.is_empty() && tx.send(StreamMsg::Delta(d.to_string())).is_err() {
                return;
            }
        }
    }
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let _ = tx.send(StreamMsg::Done);
}

/// 问一次模型，返回正文。失败时返回的是一句人话，不是错误码。
pub fn ask(cfg: &Config, key: &str, system: &str, user: &str) -> Result<String, String> {
    if key.is_empty() {
        return Err("还没设置密钥。点顶栏「设置」把密钥填进去。".into());
    }
    let url = cfg.base_or_default();
    let body = serde_json::json!({
        "model": cfg.model_or_default(),
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "stream": false,
    });

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(180))
        .build();

    let resp = agent
        .post(url)
        .set("Authorization", &format!("Bearer {key}"))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());

    match resp {
        Ok(r) => {
            let text = r
                .into_string()
                .map_err(|e| format!("读不到返回内容：{e}"))?;
            let v: serde_json::Value = serde_json::from_str(&text)
                .map_err(|_| format!("返回的不是预期的 JSON：{}", clip(&text, 200)))?;
            match v["choices"][0]["message"]["content"].as_str() {
                Some(s) => Ok(s.to_string()),
                None => Err(format!("返回里没有正文：{}", clip(&text, 200))),
            }
        }
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            Err(humanize_http(code, &body))
        }
        Err(e) => Err(format!("连不上模型服务：{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_key_says_so_in_plain_words() {
        let cfg = Config::with_defaults();
        let err = ask(&cfg, "", "sys", "hi").unwrap_err();
        assert!(err.contains("还没设置密钥"), "实际是：{err}");
    }

    #[test]
    fn defaults_are_filled_in() {
        let cfg = Config::with_defaults();
        assert_eq!(cfg.base_or_default(), crate::secret::DEFAULT_BASE);
        assert_eq!(cfg.model_or_default(), crate::secret::DEFAULT_MODEL);
    }
}
