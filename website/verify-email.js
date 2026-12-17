(() => {
  "use strict";
  const status = document.getElementById("status");
  const setup = document.getElementById("passkey-setup");
  const passkeyName = document.getElementById("passkey-name");
  const passkeyButton = document.getElementById("passkey-button");
  const recoverySetup = document.getElementById("recovery-setup");
  const recoveryList = document.getElementById("recovery-codes");
  const copyCodesButton = document.getElementById("copy-codes-button");
  const finishButton = document.getElementById("finish-button");
  let onboardingToken = "";
  let challengeId = "";
  let recoveryCodes = [];

  const setStatus = (message, state) => {
    status.textContent = message;
    status.dataset.state = state;
  };
  const fragment = new URLSearchParams(window.location.hash.slice(1));
  let emailToken = fragment.get("token") || "";
  window.history.replaceState(null, "", window.location.pathname + window.location.search);

  const post = async (path, body) => fetch("/api/v1/" + path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    cache: "no-store",
    credentials: "same-origin",
    redirect: "error",
    body: JSON.stringify(body)
  });

  const decode = value => {
    const normalized = value.replace(/-/g, "+").replace(/_/g, "/");
    const binary = atob(normalized + "=".repeat((4 - normalized.length % 4) % 4));
    return Uint8Array.from(binary, char => char.charCodeAt(0)).buffer;
  };
  const encode = buffer => {
    const bytes = new Uint8Array(buffer);
    let binary = "";
    for (const byte of bytes) binary += String.fromCharCode(byte);
    return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
  };
  const prepareCreationOptions = options => {
    const publicKey = options.publicKey || options;
    publicKey.challenge = decode(publicKey.challenge);
    publicKey.user.id = decode(publicKey.user.id);
    if (publicKey.excludeCredentials) {
      publicKey.excludeCredentials = publicKey.excludeCredentials.map(item => ({ ...item, id: decode(item.id) }));
    }
    return publicKey;
  };
  const serializeCredential = credential => ({
    id: credential.id,
    rawId: encode(credential.rawId),
    type: credential.type,
    response: {
      attestationObject: encode(credential.response.attestationObject),
      clientDataJSON: encode(credential.response.clientDataJSON),
      transports: credential.response.getTransports ? credential.response.getTransports() : []
    },
    clientExtensionResults: credential.getClientExtensionResults()
  });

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
      if (!window.isSecureContext || !navigator.credentials || !window.PublicKeyCredential) {
        setStatus("Passkeys require a supported browser on a secure connection (HTTPS). Open this link in a recent browser.", "error");
        return;
      }
      const begun = await post("accounts/mfa/passkey/begin", {
        onboarding_token: onboardingToken,
        display_name: passkeyName.value.trim() || "My first passkey"
      });
      if (!begun.ok) {
        setStatus("Email verified, but passkey setup could not start. Please contact support.", "error");
        return;
      }
      const enrollment = await begun.json();
      challengeId = enrollment.challenge_id;
      setup.hidden = false;
      setStatus("Email verified. Create your first passkey to activate your account.", "success");
    } catch {
      setStatus("The account service could not be reached. Reload only if the email link has not already been consumed.", "error");
    }
  };

  passkeyButton.addEventListener("click", async () => {
    passkeyButton.disabled = true;
    setStatus("Waiting for your device to create the passkey…", "pending");
    try {
      const begun = await post("accounts/mfa/passkey/begin", {
        onboarding_token: onboardingToken,
        display_name: passkeyName.value.trim() || "My first passkey"
      });
      if (!begun.ok) throw new Error("The passkey ceremony could not start. Reload the page and try again.");
      const enrollment = await begun.json();
      challengeId = enrollment.challenge_id;
      const credential = await navigator.credentials.create({ publicKey: prepareCreationOptions(enrollment.options) });
      if (!credential) throw new Error("Passkey creation was cancelled.");
      const response = await post("accounts/mfa/passkey/finish", {
        onboarding_token: onboardingToken,
        challenge_id: challengeId,
        credential: serializeCredential(credential)
      });
      if (!response.ok) throw new Error("The passkey could not be verified. Please try again.");
      const completed = await response.json();
      onboardingToken = "";
      challengeId = "";
      recoveryCodes = completed.recovery_codes || [];
      if (recoveryCodes.length !== 10) throw new Error("The account is active, but the recovery-code response was incomplete. Contact support before closing this page.");
      recoveryList.replaceChildren();
      for (const code of recoveryCodes) {
        const item = document.createElement("li");
        const value = document.createElement("code");
        value.textContent = code;
        item.appendChild(value);
        recoveryList.appendChild(item);
      }
      setup.hidden = true;
      recoverySetup.hidden = false;
      setStatus("Passkey created. Save all 10 recovery codes before continuing.", "success");
    } catch (error) {
      setStatus(error && error.message ? error.message : "Passkey creation failed. Try again.", "error");
    } finally {
      passkeyButton.disabled = false;
    }
  });

  copyCodesButton.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(recoveryCodes.join("\n"));
      setStatus("Recovery codes copied. Store them in a secure place.", "success");
    } catch {
      setStatus("Clipboard access was denied. Select and copy the codes manually.", "error");
    }
  });

  finishButton.addEventListener("click", () => {
    recoveryCodes = [];
    recoveryList.replaceChildren();
    recoverySetup.hidden = true;
    setStatus("Your account is ready. Your passkey and recovery codes are configured.", "success");
  });

  start();
})();
