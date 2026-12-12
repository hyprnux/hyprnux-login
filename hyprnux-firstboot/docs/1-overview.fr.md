---
title: Aperçu du premier démarrage
audience: user
---

# Aperçu du premier démarrage

L'assistant de premier démarrage est une courte série d'écrans affichés sur l'écran de connexion la première fois qu'un Hyprnux fraîchement installé démarre. Il demande les quelques choses difficiles à changer plus tard, crée le premier compte, puis ouvre votre session sur ce compte (le repli sur la console texte se termine plutôt sur l'écran de connexion).

## Quand il apparaît

Une seule fois. Il n'apparaît que sur un ordinateur qui n'a encore aucun compte utilisateur, ce que laisse l'installateur. Après la dernière étape, il n'apparaît plus jamais. Sur un ordinateur qui a déjà un compte, il n'apparaît pas, même si le paquet est installé, sauf si la première configuration a été coupée entre la création du compte et la définition de son mot de passe : il reprend alors à l'écran du mot de passe. Un compte créé en partie seulement est supprimé quand le mot de passe est envoyé, et le compte est redemandé.

## Les étapes

1. **Langue** : la langue de l'ordinateur.
2. **Clavier** : la disposition de votre clavier, puis une variante si la disposition en a.
3. **Fuseau horaire** : l'endroit où se trouve l'ordinateur.
4. **Phrase secrète du disque** : la phrase secrète qui déverrouille le disque chiffré à chaque démarrage. Elle est toujours demandée sur une nouvelle installation et ne peut pas être ignorée.
5. **Votre compte** : prénom ou nom, nom d'utilisateur et mot de passe.
6. **Nom de l'ordinateur** : comment l'ordinateur s'appelle sur un réseau, proposé à partir de votre nom.

L'assistant en console demande le nom de l'ordinateur en quatrième, avant la phrase secrète et le compte.

Une question à laquelle la configuration d'installation a déjà répondu est sautée, ou affichée déjà remplie pour que vous la vérifiiez. La phrase secrète du disque fait exception : l'installateur ne la demande jamais et aucune configuration d'installation ne la contient, elle est donc toujours demandée ici. L'installateur laisse le disque ouvert à ce premier démarrage avec une clé temporaire, si bien qu'aucune demande de phrase secrète ne s'affiche avant l'assistant. L'assistant ne saute l'étape que lorsque la machine n'a aucun disque chiffré, ou lorsqu'aucun volume ne s'ouvre plus avec cette clé (elle a déjà été remplacée, ou son fichier a disparu).

## Ce que vous ne pouvez pas y faire

- Créer plus d'un compte. D'autres comptes se créent plus tard.
- Activer la connexion automatique. L'assistant ne l'active jamais.
- Choisir l'édition ; elle se choisit à l'installation et n'est jamais demandée ici.
- Configurer le Wi-Fi, l'aspect du bureau ou tout autre réglage. Ils restent dans Réglages.

Voyez [Étapes](2-steps.md) pour ce que demande chaque écran.

## Limites

La configuration du Wi-Fi ne fait pas partie de l'assistant ; la conception la laisse à Réglages après la première connexion.
