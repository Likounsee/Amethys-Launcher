(() => {
  "use strict";
  const status = document.getElementById("status");
  const startButton = document.getElementById("start-button");
  const setStatus = (message, state) => {
    status.textContent = message;
    status.dataset.state = state;
  };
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
  const prepareOptions = (options, mode) => {
    const publicKey = structuredClone(options.publicKey || options);
    publicKey.challenge = decode(publicKey.challenge);
    if (mode === "create") {
      publicKey.user.id = decode(publicKey.user.id);
      if (publicKey.excludeCredentials) {
        publicKey.excludeCredentials = publicKey.excludeCredentials.map(item => ({ ...item, id: decode(item.id) }));
      }
    } else if (publicKey.allowCredentials) {
      publicKey.allowCredentials = publicKey.allowCredentials.map(item => ({ ...item, id: decode(item.id) }));
    }
    return publicKey;
  };
  const serialize = credential => {
    const response = credential.response;
    const serialized = {
      id: credential.id,
      rawId: encode(credential.rawId),
      type: credential.type,
      response: {
        clientDataJSON: encode(response.clientDataJSON)
      },
      clientExtensionResults: credential.getClientExtensionResults()
    };
    if (response.attestationObject) {
      serialized.response.attestationObject = encode(response.attestationObject);
      serialized.response.transports = response.getTransports ? response.getTransports() : [];
    } else {
      serialized.response.authenticatorData = encode(response.authenticatorData);
      serialized.response.signature = encode(response.signature);
      serialized.response.userHandle = response.userHandle ? encode(response.userHandle) : null;
    }
    return serialized;
  };
  const run = async () => {
    let payload;
    try {
      payload = JSON.parse(decodeURIComponent(window.location.hash.slice(1)));
    } catch {
      setStatus("La demande de passkey est invalide ou a expiré. Recommence depuis Amethys.", "error");
      return;
    }
    window.history.replaceState(null, "", window.location.pathname + window.location.search);
    if (!payload || !["get", "create"].includes(payload.mode) ||
        typeof payload.callback_url !== "string" || typeof payload.nonce !== "string" ||
        !payload.options || !payload.options.publicKey && !payload.options.challenge) {
      setStatus("La demande de passkey est incomplète. Recommence depuis Amethys.", "error");
      return;
    }
    let callback;
    try {
      callback = new URL(payload.callback_url);
    } catch {
      setStatus("Le retour local du Launcher est invalide.", "error");
      return;
    }
    if (callback.protocol !== "http:" || callback.hostname !== "127.0.0.1" ||
        !callback.port || callback.pathname !== "/complete" ||
        callback.username || callback.password || callback.search || callback.hash ||
        payload.nonce.length < 32 || payload.nonce.length > 64) {
      setStatus("Le retour de passkey doit pointer vers le port local temporaire du Launcher.", "error");
      return;
    }
    if (!window.isSecureContext || !navigator.credentials || !window.PublicKeyCredential) {
      setStatus("Ce navigateur ne prend pas en charge les passkeys sur une connexion sécurisée.", "error");
      try {
        await fetch(payload.callback_url, {
          method: "POST",
          mode: "cors",
          cache: "no-store",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ nonce: payload.nonce, cancelled: true })
        });
      } catch {}
      return;
    }
    try {
      setStatus("Valide la demande dans la fenêtre de sécurité de ton appareil…", "pending");
      const publicKey = prepareOptions(payload.options, payload.mode);
      const credential = payload.mode === "create"
        ? await navigator.credentials.create({ publicKey })
        : await navigator.credentials.get({ publicKey });
      if (!credential) throw new Error("La demande a été annulée.");
      setStatus("Validation terminée. Retour vers Amethys…", "pending");
      const response = await fetch(payload.callback_url, {
        method: "POST",
        mode: "cors",
        cache: "no-store",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ nonce: payload.nonce, credential: serialize(credential) })
      });
      if (!response.ok) throw new Error("Amethys n'a pas reçu la confirmation. Recommence depuis le Launcher.");
      setStatus("Passkey validée. Tu peux revenir dans le Launcher.", "success");
    } catch (error) {
      setStatus(error && error.message ? error.message : "La vérification de la passkey a échoué.", "error");
      try {
        await fetch(payload.callback_url, {
          method: "POST",
          mode: "cors",
          cache: "no-store",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ nonce: payload.nonce, cancelled: true })
        });
      } catch {}
      startButton.disabled = false;
    }
  };
  setStatus("Clique pour ouvrir la fenêtre sécurisée de ton appareil.", "pending");
  startButton.addEventListener("click", () => {
    startButton.disabled = true;
    run();
  });
})();
