//! Remote bodies can contain HTML, account data or credentials. Only map
//! known error codes and response classes to text that may leave the host.
use agent_domain::Invalid;
use serde_json::Value;

#[derive(Clone, Copy)]
pub(super) enum Stage {
    Exchange,
    Refresh,
    Keys,
    Models,
}

pub(super) fn code(body: &Value) -> Option<&str> {
    body["error"]["code"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .or_else(|| body["code"].as_str())
}

impl Stage {
    pub fn offline(self) -> Invalid {
        Invalid(match self {
            Self::Exchange => "交换授权时连不上 auth.openai.com。请检测主服务网络。",
            Self::Refresh => "续期时连不上 auth.openai.com。请检测主服务网络。",
            Self::Keys => "无法获取 OpenAI 的签名公钥。请检测主服务网络后重新登录。",
            Self::Models => "读取模型时连不上 api.openai.com。请检测主服务网络。",
        })
    }

    pub fn response(self, status: u16, body: &[u8]) -> Invalid {
        let data = serde_json::from_slice(body).unwrap_or_default();
        let detail = code(&data);
        Invalid(match (self, status, detail) {
            (Self::Exchange, _, Some("invalid_grant")) => "这次授权码已失效。请生成新的登录链接。",
            (Self::Exchange, _, Some("invalid_client")) => {
                "OpenAI 未接受这次应用注册。请重新接入 ChatGPT。"
            }
            (_, _, Some("missing_originator" | "invalid_authorize_request")) => {
                "OpenAI 未接受这次登录请求，请关闭旧授权页，重新生成登录链接。"
            }
            (Self::Models, 403, Some("unsupported_country_region_territory")) => {
                "读取模型被拒绝（HTTP 403）。OpenAI 不支持主服务所在的访问地区。"
            }
            (_, 403, Some("unsupported_country_region_territory")) => {
                "授权请求被拒绝（HTTP 403）。OpenAI 不支持主服务所在的访问地区。"
            }
            (_, 403, Some("subscription_sharing_user_not_eligible")) => {
                "OpenAI 明确表示所选账号、工作区或策略不允许使用 ChatGPT 套餐（HTTP 403）。"
            }
            (_, 403, Some("subscription_sharing_route_not_supported")) => {
                "OpenAI 不支持当前套餐请求路径（HTTP 403）。请检查主服务版本。"
            }
            (
                _,
                403,
                Some(
                    "chatpass_v2_scope_not_authorized"
                    | "chatpass_v2_invalid_authorization_context"
                    | "insufficient_scope",
                ),
            ) => "OpenAI 未接受这次请求的授权范围（HTTP 403）。请检查应用授权。",
            (Self::Exchange, 403, _) => {
                "交换授权被拒绝（HTTP 403）。请检测主服务到 auth.openai.com 的连接和访问限制。"
            }
            (Self::Refresh, 403, _) => {
                "续期被拒绝（HTTP 403）。请检查主服务对 auth.openai.com 的访问限制。"
            }
            (Self::Keys, 403, _) => {
                "获取签名公钥被拒绝（HTTP 403）。请检测主服务到 auth.openai.com 的连接。"
            }
            (Self::Models, 403, _) => {
                "读取模型被拒绝（HTTP 403）。请检测主服务到 api.openai.com 的连接和访问限制。"
            }
            (Self::Exchange, 400 | 401, _) => "OpenAI 未接受这次授权交换。请生成新的登录链接。",
            (Self::Models, 401, _) => "读取模型时授权未被接受（HTTP 401）。请核对登录的账号。",
            (Self::Models, 429, _) => "读取模型过于频繁（HTTP 429）。请稍后重新读取。",
            (_, 429, _) => "登录请求过于频繁（HTTP 429）。请稍后重试。",
            (Self::Models, _, _) => "OpenAI 暂时无法提供模型列表，请稍后重新读取。",
            (Self::Keys, _, _) => "OpenAI 暂时无法提供签名公钥，请稍后重新登录。",
            (Self::Refresh, _, _) => "OpenAI 暂时无法续期，请稍后重试。",
            (Self::Exchange, _, _) => "OpenAI 未完成授权交换，请稍后重新登录。",
        })
    }
}
