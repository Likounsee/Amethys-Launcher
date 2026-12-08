(() => {
  "use strict";
  const status = document.getElementById("status");
  const setup = document.getElementById("totp-setup");
  const secretInput = document.getElementById("totp-secret");
  const codeInput = document.getElementById("totp-code");
  const confirmButton = document.getElementById("confirm-button");
  let onboardingToken = "";
  let credentialId = "";

  const setStatus = (message, state) => {
    status.textContent = message;
    status.dataset.state = state;
  };
  const fragment = new URLSearchParams(window.location.hash.slice(1));
  let emailToken = fragment.get("token") || "";
  window.history.replaceState(null, "", window.location.pathname + window.location.search);

  const post = async (path, body) => {
    const response = await fetch("/api/v1/" + path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      cache: "no-store",
      credentials: "same-origin",
      redirect: "error",
      body: JSON.stringify(body)
    });
    return response;
  };

  const start = async () => {
    if (!emailToken || emailToken.length > 64) {
      setStatus("This verification link is missing or invalid. Request a new email from Amethys.", "error");
      return;
    }
    try {
      const verified = await post("accounts/email/verify", { token: emailToken });
      if (!verified.ok) {
        setStatus("This verification link has expired or has already been used. Request a new email from Amethys.", "error");
        return;
      }
      emailToken = "";
      const onboarding = await verified.json();
      onboardingToken = onboarding.onboarding_token;
      const begun = await post("accounts/mfa/totp/begin", {
        onboarding_token: onboardingToken,
        display_name: "Primary authenticator",
        account_label: "Amethys account"
      });
      if (!begun.ok) {
        setStatus("Email verified, but authenticator setup could not start. Please contact support before requesting another verification link.", "error");
        return;
      }
      const enrollment = await begun.json();
      credentialId = enrollment.credential_id;
      const uri = new URL(enrollment.otpauth_uri);
      secretInput.value = uri.searchParams.get("secret") || "";
      if (!secretInput.value) {
        setStatus("The authenticator setup response was invalid. Please contact support.", "error");
        return;
      }
      setup.hidden = false;
      setStatus("Email verified. Add the secret to your authenticator app, then enter its current six-digit code.", "success");
      codeInput.focus();
    } catch {
      setStatus("The account service could not be reached. You can reload this page only if the email link has not already been consumed.", "error");
    }
  };

  confirmButton.addEventListener("click", async () => {
    const code = codeInput.value.trim();
    if (!/^[0-9]{6}$/.test(code)) {
      setStatus("Enter the six-digit code from your authenticator app.", "error");
      codeInput.focus();
      return;
    }
    confirmButton.disabled = true;
    setStatus("Activating your account…", "pending");
    try {
      const response = await post("accounts/mfa/totp/confirm", {
        onboarding_token: onboardingToken,
        credential_id: credentialId,
        code
      });
      if (response.status !== 204) {
        setStatus("The code was rejected or this setup has expired. Check your authenticator and try again.", "error");
        return;
      }
      onboardingToken = "";
      credentialId = "";
      secretInput.value = "";
      codeInput.value = "";
      setup.hidden = true;
      setStatus("Your email and authenticator are verified. Your Amethys account is ready.", "success");
    } catch {
      setStatus("The account service could not be reached. Try again while this setup remains valid.", "error");
    } finally {
      confirmButton.disabled = false;
    }
  });

  start();
})();
