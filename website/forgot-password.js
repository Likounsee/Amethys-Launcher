(() => {
  "use strict";
  const form = document.getElementById("request-form");
  const emailInput = document.getElementById("email");
  const button = document.getElementById("submit-button");
  const status = document.getElementById("status");

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const email = emailInput.value.trim();
    if (!email || email.length > 254 || !emailInput.validity.valid) {
      status.textContent = "Enter a valid email address.";
      status.dataset.state = "error";
      return;
    }

    button.disabled = true;
    status.textContent = "Sending request…";
    status.dataset.state = "pending";
    try {
      const response = await fetch("/api/v1/accounts/password/reset/request", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        cache: "no-store",
        credentials: "same-origin",
        redirect: "error",
        body: JSON.stringify({ email })
      });
      if (response.status === 202) {
        emailInput.value = "";
        status.textContent = "If an eligible account exists for that address, a recovery link will arrive shortly.";
        status.dataset.state = "success";
      } else if (response.status === 429) {
        status.textContent = "Too many requests. Please wait before trying again.";
        status.dataset.state = "error";
      } else {
        status.textContent = "The request could not be completed. Please try again later.";
        status.dataset.state = "error";
      }
    } catch {
      status.textContent = "The account service could not be reached. Please try again later.";
      status.dataset.state = "error";
    } finally {
      button.disabled = false;
    }
  });
})();
