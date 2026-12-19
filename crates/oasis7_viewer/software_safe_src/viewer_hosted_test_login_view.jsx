import { Show } from "solid-js";
import { isHostedTestLoginOptedIn } from "./viewer_hosted_test_login_policy.js";

export function shouldShowHostedTestLogin() {
  return isHostedTestLoginOptedIn(window.location);
}

export function HostedTestLoginOptIn(props) {
  const locale = () => props.locale?.() ?? "en";
  const tr = props.tr;
  return (
    <Show when={shouldShowHostedTestLogin()}>
      <div class="stack" data-viewer-fixture-state="hosted_test_login_opt_in">
        <div class="toolbar">
          <button
            type="button"
            data-auth-action="test-login"
            disabled={props.core.state.hostedLogin.startInFlight || props.core.state.auth.issueInFlight}
            onClick={() => {
              void props.core.startHostedTestLogin();
            }}
          >
            {tr(locale(), "免邮箱测试登录", "Email-free Test Login")}
          </button>
        </div>
        <div class="feedback-detail">
          {tr(
            locale(),
            "仅用于显式开启测试入口的托管环境；身份与玩家会话仍由后端签发。",
            "For an explicitly opted-in hosted test lane; identity and player session still come from the backend.",
          )}
        </div>
      </div>
    </Show>
  );
}
