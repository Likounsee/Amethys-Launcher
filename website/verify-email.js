(() => {
  "use strict";
  const status = document.getElementById("status");
  if (status) {
    status.textContent =
      "Your verification email contains a six-digit code. Open the Amethys Launcher, enter the code there, then follow the authenticator setup shown in the app.";
    status.dataset.state = "info";
  }
})();
