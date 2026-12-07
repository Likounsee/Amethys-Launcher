# Amethys Account System — infrastructure et exploitation

> Plan opérationnel cible. Aucun hébergeur, domaine ou fournisseur e-mail de production n'est encore sélectionné.

## 1. Environnements

- Local : PostgreSQL de développement et fournisseur e-mail simulé.
- CI : base éphémère, données synthétiques, aucune clé production.
- Staging : infrastructure isolée et tests de bout en bout.
- Production : région/fournisseurs sélectionnés après analyse juridique, contractuelle et sécurité.

Aucun secret, compte de service ou DB n'est partagé entre environnements.

## 2. Déploiement minimal cible

1. DNS et protection réseau.
2. Reverse proxy/ingress HTTPS.
3. Processus Rust account-server.
4. PostgreSQL privé, non exposé à Internet.
5. Worker asynchrone.
6. Fournisseur e-mail transactionnel.
7. Sauvegardes chiffrées hors serveur primaire.
8. Métriques, logs et alertes.

API et worker peuvent provenir du même artefact, avec des permissions DB adaptées. Kubernetes n'est pas obligatoire au départ. Un conteneur OCI ou service système durci peut suffire.

## 3. Choix hébergeur

Critères : région UE pour le lancement européen sous réserve de l'analyse, DPA et sous-traitants transparents, chiffrement, contrôle d'accès, backups/restauration, disponibilité, support, portabilité, coûts prévisibles et sécurité d'administration.

Le fournisseur final, le budget et le SLA restent à choisir. Aucun coût n'est présumé.

## 4. E-mails

Fournisseur transactionnel derrière un adapter :
- vérification d'adresse ;
- reset et récupération ;
- alertes de sécurité ;
- notifications familiales/modération configurées.

Configurer SPF, DKIM et DMARC ; liens courts, expirants et à usage unique ; jetons hashés ; templates localisés ; limitation d'envoi ; gestion des rebonds. Ne jamais considérer l'e-mail seul comme MFA forte.

Le fournisseur traite nécessairement l'adresse et le contenu technique du message pour le délivrer ; il doit être encadré et ne pas réutiliser ces données pour sa propre publicité.

## 5. Sauvegardes

Politique à finaliser après choix de fournisseur et objectifs RPO/RTO :
- sauvegardes complètes régulières ;
- WAL archiving/PITR si disponible ;
- copies chiffrées hors du compte ou domaine de production ;
- rétention documentée et limitée ;
- accès backups séparé ;
- protection contre suppression accidentelle/ransomware ;
- clés protégées séparément ;
- alertes d'échec.

Une sauvegarde n'est valide qu'après un test de restauration.

## 6. Reprise après incident

1. Déclarer incident et geler les déploiements.
2. Évaluer intégrité DB et secrets.
3. Isoler les composants compromis.
4. Choisir le point de restauration.
5. Restaurer en environnement isolé.
6. Vérifier schéma, migrations, comptes et sessions.
7. Révoquer les sessions/credentials potentiellement compromis.
8. Remettre en ligne progressivement.
9. Informer les utilisateurs si nécessaire.
10. Documenter cause, impact et corrections.

RPO (perte de données acceptable) et RTO (temps de reprise) doivent être décidés après estimation des coûts, pas inventés.

## 7. Observabilité

Métriques : disponibilité/latence API, erreurs par route, pool DB, retards outbox, e-mails, échecs auth agrégés, réutilisation refresh, récupération, CPU/mémoire/disque, âge de la dernière sauvegarde et résultat du dernier restore.

Logs structurés UTC, request ID, aucune valeur de mot de passe/token/MFA, adresse complète ou contenu privé. IP minimisée. Accès logs contrôlé et audité.

## 8. Pipeline

Format/lint/tests Rust, tests PostgreSQL, tests contrat API, scan dépendances/secrets, build artefact immuable, staging, smoke tests, validation migration, approbation production, déploiement progressif, health checks et rollback.

Migrations selon stratégie expand/contract pour permettre coexistence temporaire de versions serveur.

## 9. Mode hors ligne du launcher

Bibliothèque locale et jeux configurés restent accessibles. Le compte affiche service indisponible/session expirée. Les fonctions distantes sont désactivées. Les mutations non confirmées restent non confirmées. Retries avec backoff et idempotence.

## 10. Décisions avant production

- Hébergeur et région.
- Domaine API et DNS.
- Mode d'exploitation PostgreSQL.
- Fournisseur e-mail.
- KMS/secret manager.
- Stockage et rétention backup.
- RPO/RTO.
- Budget et disponibilité cible.
- Obligations légales par marché.
- Prestataire de paiement uniquement si checkout Amethys décidé.

## 11. Runbooks

Écrire et tester : API indisponible, DB indisponible, secret divulgué/rotation, admin compromis, vol de refresh tokens, e-mail bloqué, backup échoué, restauration complète, migration échouée, incident données personnelles et suspension d'intégration externe.
