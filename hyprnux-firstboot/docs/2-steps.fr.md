---
title: Étapes du premier démarrage
audience: user
---

# Étapes du premier démarrage

Chaque réponse est appliquée quand vous appuyez sur **Suivant**, sauf le compte : lorsque l'écran du nom de l'ordinateur vient après lui, le compte est créé quand vous appuyez sur **Terminer**, sur cet écran. **Retour** revient à l'étape précédente. Pendant que l'assistant travaille, les boutons attendent et l'écran dit ce qui se passe (par exemple « Réglage du fuseau horaire… »).

## Langue

Titre **Langue** : « La langue de cet ordinateur. » Choisissez-en une dans la liste. Le champ de recherche s'intitule **Rechercher**. La liste contient les langues que le système peut générer (ses paramètres régionaux UTF-8). L'assistant graphique ne garde que celles pour lesquelles il a une traduction ; l'assistant en console les liste toutes.

Dans l'assistant graphique, ses textes passent dans une langue dès que vous cliquez dessus ou que vous vous y déplacez avec les flèches, avant **Suivant** (taper dans la recherche ne les fait pas changer) ; rien n'est appliqué avant **Suivant**. Quand la configuration d'installation a enregistré une langue, l'assistant démarre dans cette langue, et elle est sélectionnée.

## Clavier

Titre **Clavier** : « La disposition de votre clavier. » Choisissez une disposition. Si elle a des variantes, une seconde liste suit, **Variante du clavier** : « Une variante de cette disposition, si la vôtre diffère. » La première ligne, **Par défaut**, est celle de la disposition elle-même. Un champ, « Tapez ici pour essayer votre clavier », s'affiche sous les listes ; il écrit avec le clavier en cours d'utilisation jusqu'à ce que vous appuyiez sur **Suivant**. Le nouveau clavier s'applique ensuite aussitôt, sans redémarrage : l'assistant le transmet au compositeur propre de l'écran de connexion et le relit. Si le compositeur le refuse, affiche un autre clavier à la relecture, ou ne répond pas dans les 4 secondes, l'écran de connexion redémarre sur le nouveau clavier et reprend à l'étape suivante. Ce redémarrage prévu n'est pas compté comme un échec (jusqu'à 5 par démarrage). La console texte, et l'écran où se saisit la phrase secrète du disque, suivent le clavier que vous avez choisi.

## Fuseau horaire

Titre **Fuseau horaire** : « Où se trouve cet ordinateur. » Choisissez un fuseau dans la liste. Seul le fuseau horaire est réglé ; l'assistant ne touche pas à la synchronisation de l'heure.

Dans l'assistant graphique, chaque fuseau affiche à côté son décalage par rapport à UTC au moment où la liste est construite, heure d'été comprise, par exemple « UTC+01:00 » pour Europe/Paris en hiver et « UTC+02:00 » en été (« UTC » quand il n'y en a pas). Un fuseau dont le décalage ne peut pas être lu n'en affiche aucun. La recherche porte sur les noms de fuseau seulement, pas sur les décalages.

## Phrase secrète du disque

L'installateur ne demande jamais de phrase secrète du disque, et aucune configuration d'installation n'en contient. Il laisse le disque ouvert à ce premier démarrage avec une clé temporaire, si bien qu'aucune demande ne s'affiche avant l'assistant ; cet écran est celui où vous choisissez votre propre phrase secrète. Il est toujours affiché sur une nouvelle installation et ne peut pas être ignoré, et le compte ne peut pas être créé avant que cette étape soit terminée. L'assistant ne la saute que lorsque la machine n'a aucun disque chiffré, ou lorsqu'aucun volume ne s'ouvre avec la clé temporaire (elle a déjà été remplacée, ou son fichier a disparu). Il le vérifie sur le disque avec le fichier de la clé ; aucun indicateur ni marqueur n'en décide. Il n'y a aucun moyen de garder la clé temporaire.

Titre **Phrase secrète du disque** : « Elle protège vos fichiers si l'ordinateur est perdu ou volé. » L'écran ne mentionne pas la clé temporaire.

- Champs : **Nouvelle phrase secrète** et **Confirmez la phrase secrète** (**Afficher la phrase secrète** les affiche). 8 caractères au moins ; les deux doivent correspondre.
- Sous les champs : « Elle est demandée à chaque démarrage, avec le clavier choisi. » En dessous, à part, dans la couleur d'avertissement : « Conservez-la précieusement : sans elle, personne ne pourra récupérer vos fichiers, même avec cet ordinateur. » Les deux s'affichent dans tous les états de l'écran.
- Le changement peut prendre plusieurs minutes (« Cela peut prendre plusieurs minutes. Gardez l'ordinateur allumé. »). L'assistant ajoute votre phrase secrète au disque et vérifie qu'elle l'ouvre, reconstruit les images de démarrage pour que le disque la demande avec le clavier que vous avez choisi, puis retire la clé temporaire et vérifie qu'elle n'ouvre rien.
- Si une étape échoue, l'écran affiche une erreur, l'assistant ne se termine pas, et **Réessayer** reprend. Quand le changement n'est peut-être qu'en partie fait, l'erreur dit « Changement peut-être partiel. Réessayez. » Après une coupure de courant, il reprend aussi.
- Un champ **Phrase secrète actuelle** ne s'affiche qu'après que le disque a refusé ce que vous avez saisi, avec « Le disque a déjà une phrase secrète : saisissez-la d'abord. » au-dessus. Il demande la phrase secrète que le disque a maintenant, et la nouvelle doit alors en différer.

L'étape du clavier vient avant celle-ci exprès : la phrase secrète est saisie à chaque démarrage avec le clavier que vous avez choisi. Un changement de clavier après la phrase secrète redemande la phrase secrète ; saisissez-la de nouveau.

Tant que l'assistant n'a pas terminé cette étape, la clé temporaire est stockée sur la partition de démarrage non chiffrée, si bien que quiconque détient le disque peut la lire ; une fois l'étape faite, cette clé n'ouvre rien.

## Votre compte

Titre **Votre compte** : « Qui utilisera cet ordinateur. »

| Champ | Règle |
|-------|-------|
| **Prénom ou nom (facultatif)** | Peut être vide. 64 caractères au plus. Ni deux-points, ni virgule, ni signe égal, ni caractère de contrôle, ni caractère qui change la direction du texte. Pas d'espace au début ni à la fin. |
| **Nom d'utilisateur** | Minuscules, chiffres, `-` et `_` ; commence par une minuscule ou `_` ; de 1 à 32 caractères. Pas un nom réservé (comme `root`, `wheel`, `dbus`, ou tout nom commençant par `systemd-` ou `hyprnux`), pas un nom existant. |
| **Mot de passe** | 8 caractères au moins. Le contrôle de qualité des mots de passe du système peut refuser un mot de passe faible : « Ce mot de passe a été refusé. » |
| **Confirmez le mot de passe** | Doit correspondre : « Les deux mots de passe diffèrent. » **Afficher le mot de passe** affiche les deux. |

Le mot de passe n'est ni rogné ni modifié : ce que vous saisissez est ce que reçoit la connexion.

## Nom de l'ordinateur

Titre **Nom de l'ordinateur** : « Son nom sur un réseau. » Il vient après le compte et s'ouvre sur un nom construit à partir de celui-ci : `hyprnux-` et le premier mot de votre nom (`hyprnux-de-` en français), que vous pouvez changer. Les règles, affichées sous le champ quand elles ne sont pas respectées :

| Règle | Message |
|-------|---------|
| Non vide | **Suivant** n'est pas disponible tant qu'un nom n'est pas saisi ; aucun message n'est affiché. |
| 63 caractères au plus | 63 caractères au plus. |
| Minuscules, chiffres et tirets | Minuscules, chiffres et tirets uniquement. |
| Pas de tiret en premier ni en dernier | Pas de tiret au début ni à la fin. |

## Terminer

L'écran du nom de l'ordinateur est le dernier, et son bouton s'intitule **Terminer** : il enregistre le nom de l'ordinateur, crée le compte et définit son mot de passe. Quand le nom de l'ordinateur n'a pas besoin d'écran (déjà défini, ou fixé par la configuration d'installation), l'écran du compte est le dernier et porte **Terminer**. **Terminer** ferme la configuration et ouvre votre session sur le nouveau compte avec le nom d'utilisateur et le mot de passe que vous avez saisis. Aucun écran de connexion n'est affiché.

## Valeurs par défaut

À part ce que la configuration d'installation a rempli, les étapes démarrent vides, sauf que la liste des langues démarre sur la langue de l'écran et la liste des claviers sur le clavier en cours d'utilisation, et la liste des fuseaux sur le fuseau du pays de la langue (Europe/Paris pour français (France) ; pour un pays à plusieurs fuseaux, sa capitale ou son fuseau le plus peuplé, comme America/New_York pour les États-Unis). Une langue sans pays, comme « fr » seul, ne présélectionne aucun fuseau, et l'emplacement n'est jamais cherché sur le réseau. Les réponses déjà remplies s'affichent avec « Défini par l'installation. Vérifiez et continuez. » et sont appliquées quand vous appuyez sur **Suivant**. Le nom d'utilisateur et le nom complet de l'installateur sont proposés sur l'écran du compte. Le nom d'utilisateur suit le nom au fur et à mesure que vous le saisissez (son premier mot) jusqu'à ce que vous en saisissiez un vous-même, et le nom de l'ordinateur est proposé à partir de votre nom. La phrase secrète du disque n'est jamais préremplie : aucune configuration d'installation n'en contient.
