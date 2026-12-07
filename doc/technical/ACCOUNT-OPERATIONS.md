# Amethys Account System — infrastructure et exploitation

> Décision d'architecture : **Scaleway, région Paris (fr-par)**. Ce choix fixe le fournisseur de référence pour construire et tester l'infrastructure 0.4.0 ; il ne signifie pas qu'un compte cloud, un domaine ou un environnement de production existe déjà.

## 1. Environnements

- Local : PostgreSQL de développement et fournisseur e-mail simulé.
- CI : base éphémère, données synthétiques, aucune clé production.
- Staging : environnement Scaleway isolé de la production, avec données synthétiques.
- Production : région Paris, activée uniquement après validation juridique, contractuelle, sécurité et budget.

Aucun secret, compte de service ou DB n'est partagé entre environnements.

## 2. Architecture d'hébergement retenue

### Fournisseur et région

- Fournisseur : **Scaleway**.
- Région primaire : **Paris (fr-par)**.
- API et worker : instances virtuelles Scaleway exécutant des conteneurs OCI.
- Base : Managed PostgreSQL dans la région Paris.
- Réseau : VPC privé entre API, worker et base ; endpoint public de PostgreSQL désactivé.
- Entrée publique : DNS + ingress HTTPS, seul point d'entrée de l'API.
- Sauvegardes : copies chiffrées et exportables, indépendantes du serveur primaire.
- Secrets : Secret Manager/KMS ou solution équivalente, après validation de disponibilité régionale, droits IAM et conditions de récupération des clés.

La documentation Scaleway confirme la disponibilité de PostgreSQL managé à Paris, la possibilité de endpoints privés VPC et le chiffrement au repos activable. Le chiffrement en transit doit aussi être configuré côté client PostgreSQL avec validation stricte du certificat (verify-full). Les accès administratifs du fournisseur existent dans le modèle de responsabilité partagée : il ne faut donc pas promettre que personne chez le fournisseur ne peut techniquement intervenir sur l'infrastructure.

### Topologie initiale

1. Une instance virtuelle pour le conteneur account-server et le worker (processus séparés, même image si pertinent).
2. Un ingress HTTPS avec certificats renouvelés automatiquement.
3. Une instance Managed PostgreSQL privée, sans endpoint public.
4. Un VPC et des règles réseau n'autorisant que les flux nécessaires.
5. Un service de secrets et des identités IAM dédiées par environnement.
6. Une cible de sauvegarde distincte du serveur et des identifiants de production.
7. Un environnement staging distinct, avec sa propre base, ses propres secrets et son propre domaine.

Ce premier palier privilégie une architecture simple. Une seule instance applicative reste un point de défaillance : avant une ouverture à grande échelle, ajouter une seconde instance dans une zone distincte, un répartiteur et une stratégie de bascule DB si les objectifs de disponibilité l'exigent. Ne pas annoncer de haute disponibilité tant que cette topologie n'est pas effectivement déployée et testée.

### Dimensionnement de départ à budgéter

Les tarifs publics Scaleway consultés affichent notamment, à Paris :
- Instance General Purpose BASIC3-X2C-4G : environ **28,79 € HT/mois** ;
- PostgreSQL Production Optimized DB-POP2-2C-8G : environ **0,1434 €/heure**, soit environ **104,68 € HT pour 730 heures**.

Soit un ordre de grandeur d'environ **133,47 € HT/mois (environ 134 €)** pour ces deux ressources seules. Ce n'est pas un devis complet : stockage, sauvegardes, adresses IP, trafic éventuel, ingress/load balancer, secrets, e-mail, taxes et options HA peuvent s'ajouter. Les prix et la disponibilité doivent être revérifiés dans la console avant commande. Pour le développement et le staging, utiliser des tailles inférieures et arrêter les ressources inutilisées.

## 3. Sécurité d'exploitation

- PostgreSQL n'est jamais directement accessible depuis Internet.
- Activer le chiffrement au repos et TLS avec validation stricte du certificat pour chaque connexion DB.
- Refuser les règles réseau larges comme 0.0.0.0/0.
- Séparer les identités IAM humaines, CI, API, worker et sauvegardes.
- Aucun secret dans le dépôt, les images, les variables en clair, les journaux ou les tickets.
- Accès administrateur cloud protégé par MFA résistante au phishing et journalisé.
- Patches système et images de conteneurs suivis ; images épinglées par digest en production.
- Reverse proxy limité en taille de requête, connexions, débit et méthodes HTTP.
- Pare-feu restrictif, ports d'administration non publics, accès d'urgence contrôlé.
- Scanner les images, dépendances, secrets et configurations IaC dans la CI.

Le chiffrement au repos fourni par l'hébergeur ne remplace pas le chiffrement indépendant des exports et sauvegardes logiques. Les clés de sauvegarde doivent être séparées de la base et des permissions d'accès distinctes.

## 4. Choix d'exploitation

- Monolithe modulaire Rust/Axum, pas de microservices au démarrage.
- Conteneurs OCI sur instances virtuelles ; **pas de Kubernetes au départ**.
- PostgreSQL managé pour déléguer patching, supervision de base et opérations DB courantes.
- SQLx et migrations versionnées dans le dépôt.
- Outbox PostgreSQL et worker Tokio ; Redis et broker externes non requis au départ.
- Staging isolé et déploiement progressif.
- Infrastructure décrite en code (IaC) avant la création de la production, avec revue des changements.

L'architecture reste portable : conteneurs OCI, PostgreSQL standard, migrations SQL et stockage objet exportable. Le code métier ne doit pas dépendre d'une API propriétaire Scaleway.

## 5. Conditions contractuelles et résidence des données

Avant la production, vérifier et archiver :
- DPA et liste actualisée des sous-traitants ;
- lieux exacts de stockage, réplication, sauvegarde et support ;
- accès administratifs possibles du fournisseur ;
- conditions de transfert hors EEE et garanties associées ;
- réversibilité, export et suppression à la fin du contrat ;
- SLA, limites HA/PITR, RPO/RTO réellement garantis ;
- coûts complets et conditions de facturation.

Ne pas affirmer que toutes les données restent exclusivement en France avant d'avoir vérifié les flux de tous les sous-traitants, notamment e-mail, support, sauvegardes et observabilité.

## 6. E-mails

Fournisseur transactionnel derrière un adapter :
- vérification d'adresse ;
- reset et récupération ;
- alertes de sécurité ;
- notifications familiales/modération configurées.

Configurer SPF, DKIM et DMARC ; liens courts, expirants et à usage unique ; jetons hashés ; templates localisés ; limitation d'envoi ; gestion des rebonds. Ne jamais considérer l'e-mail seul comme MFA forte.

Le fournisseur traite nécessairement l'adresse et le contenu technique du message pour le délivrer ; il doit être encadré et ne pas réutiliser ces données pour sa propre publicité.

## 7. Sauvegardes

Politique à finaliser après choix des objectifs RPO/RTO :
- sauvegardes complètes régulières ;
- WAL archiving/PITR si disponible et contractuellement adapté ;
- copies chiffrées hors du compte ou domaine de production ;
- rétention documentée et limitée ;
- accès backups séparé ;
- protection contre suppression accidentelle/ransomware ;
- clés protégées séparément ;
- alertes d'échec.

Une sauvegarde n'est valide qu'après un test de restauration complet. Ne pas confondre snapshots du fournisseur et sauvegarde indépendante.

## 8. Reprise après incident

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

## 9. Observabilité

Métriques : disponibilité/latence API, erreurs par route, pool DB, retards outbox, e-mails, échecs auth agrégés, réutilisation refresh, récupération, CPU/mémoire/disque, âge de la dernière sauvegarde et résultat du dernier restore.

Logs structurés UTC, request ID, aucune valeur de mot de passe/token/MFA, adresse complète ou contenu privé. IP minimisée. Accès logs contrôlé et audité.

## 10. Pipeline

Format/lint/tests Rust, tests PostgreSQL, tests contrat API, scan dépendances/secrets, build artefact immuable, staging, smoke tests, validation migration, approbation production, déploiement progressif, health checks et rollback.

Migrations selon stratégie expand/contract pour permettre coexistence temporaire de versions serveur.

## 11. Mode hors ligne du launcher

Bibliothèque locale et jeux configurés restent accessibles. Le compte affiche service indisponible/session expirée. Les fonctions distantes sont désactivées. Les mutations non confirmées restent non confirmées. Retries avec backoff et idempotence.

## 12. Décisions restant ouvertes avant production

- Domaine API et DNS.
- Fournisseur e-mail et contrat de traitement.
- Choix final du service de secrets/KMS.
- Stockage de sauvegarde, rétention, RPO/RTO.
- Besoin et coût de la seconde instance et de la HA DB.
- Budget maximal et disponibilité cible.
- Obligations légales par marché.
- Prestataire de paiement uniquement si checkout Amethys décidé.

## 13. Runbooks

Écrire et tester : API indisponible, DB indisponible, secret divulgué/rotation, admin compromis, vol de refresh tokens, e-mail bloqué, backup échoué, restauration complète, migration échouée, incident données personnelles et suspension d'intégration externe.
