(() => {
  "use strict";

  const form = document.getElementById("reset-form");
  const passwordInput = document.getElementById("new-password");
  const confirmationInput = document.getElementById("confirm-password");
  const submitButton = document.getElementById("submit-button");
  const status = document.getElementById("status");

  const fragment = new URLSearchParams(window.location.hash.slice(1));
  let token = fragment.get("token") || "";
  // Remove the bearer proof from the address bar and browser history immediately.
  window.history.replaceState(null, "", window.location.pathname + window.location.search);

  const setStatus = (message, state) => {
    status.textContent = message;
    status.dataset.state = state;
  };

  if (!token || token.length > 64) {
    form.hidden = true;
    setStatus("This password-reset link is missing or invalid. Request a new one from Amethys.", "error");
    return;
  }

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const password = passwordInput.value;
    const confirmation = confirmationInput.value;
    if ([...password].length < 8 || [...password].length > 128 || new TextEncoder().encode(password).length > 1024
      || !/\\p{Lu}/u.test(password) || !/\\p{Ll}/u.test(password) || !/[0-9]/.test(password)
      || !/[^\p{L}\p{N}\s]/u.test(password)) {
      setStatus("Use 8 to 128 characters, including uppercase and lowercase letters, a number, and a symbol.", "error");
      return;
    }
    if (password !== confirmation) {
      setStatus("The passwords do not match.", "error");
      confirmationInput.focus();
      return;
    }

    submitButton.disabled = true;
    setStatus("Updating your password…", "pending");
    try {
      const response = await fetch("/api/v1/accounts/password/reset/confirm", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        cache: "no-store",
        credentials: "same-origin",
        redirect: "error",
        body: JSON.stringify({ token, new_password: password })
      });
      if (response.status !== 204) {
        const message = response.status === 401
          ? "This link has expired or has already been used. Request a new one from Amethys."
          : response.status === 409
            ? "Choose a password different from your current password."
            : "The password could not be updated. Please try again later.";
        setStatus(message, "error");
        return;
      }
      token = "";
      passwordInput.value = "";
      confirmationInput.value = "";
      form.hidden = true;
      setStatus("Your password has been updated. All previous sessions have been signed out.", "success");
    } catch {
      setStatus("The account service could not be reached. You can retry while this link remains valid.", "error");
    } finally {
      submitButton.disabled = false;
    }
  });
})();
