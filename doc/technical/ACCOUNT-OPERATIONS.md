# Amethys Account System — infrastructure et exploitation

> Plan opérationnel cible. Hébergeur de référence proposé : Scaleway, région Paris ; validation contractuelle, juridique, sécurité et budget encore requise. Aucun service de production n'est actuellement déployé.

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

### Décision de référence : Scaleway Paris

Pour le premier déploiement européen, retenir **Scaleway en région Paris (`fr-par`) comme choix de référence**, sous réserve de validation finale du DPA, des sous-traitants, des lieux de traitement et de sauvegarde, du support, de la réversibilité, du SLA et du budget. Scaleway documente la disponibilité de PostgreSQL managé à Paris ainsi que des options de chiffrement au repos et de haute disponibilité. Ce choix est une décision d'architecture cible : aucun compte, domaine ou service de production n'est créé à ce stade.

Déploiement cible :
- API Rust/Axum sur Compute Instances ou Containers, derrière un ingress HTTPS ;
- PostgreSQL managé privé en `fr-par`, sans accès Internet public ;
- réseau privé entre API, worker et base ;
- Secret Manager/KMS pour les secrets et clés, avec accès par identité de service ;
- sauvegardes chiffrées et exportables, avec une copie indépendante du serveur primaire et tests de restauration ;
- environnement de staging isolé de la production.

Le chiffrement au repos fourni par l'hébergeur ne remplace pas le chiffrement indépendant des exports et sauvegardes logiques. Les sauvegardes doivent être chiffrées avant stockage externe, avec des clés séparées de la base et des permissions d'accès distinctes.

Sources fournisseur à revalider avant achat :
- Disponibilité par région : https://www.scaleway.com/fr/product-availability-by-region/
- Concepts PostgreSQL managé et chiffrement : https://www.scaleway.com/en/docs/managed-databases-for-postgresql-and-mysql/concepts/
- Tarifs Managed Databases : https://www.scaleway.com/fr/tarifs/managed-databases/

### Conditions de validation

Vérifier le DPA et la liste des sous-traitants, les lieux précis de stockage/réplication/backup, les conditions d'accès du support, les options et limites HA/PITR, les RPO/RTO réellement garantis, les coûts complets (compute, DB, stockage, trafic, sauvegardes), la procédure de sortie et un test de restauration complet. Ne pas annoncer une résidence exclusivement française avant d'avoir vérifié tous les flux et sous-traitants.

L'architecture reste portable : conteneurs OCI, PostgreSQL standard, migrations SQL, stockage objet compatible et configuration par variables/secrets. Le choix du fournisseur ne doit pas introduire de dépendance propriétaire dans le domaine métier.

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

- Validation finale Scaleway Paris et région de secours éventuelle.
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
