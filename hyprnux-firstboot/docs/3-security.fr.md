---
title: Sécurité du premier démarrage
audience: contributor
---

# Sécurité du premier démarrage

L'assistant tourne avant qu'aucun compte n'existe, il est donc conçu pour ne faire confiance à rien de ce qu'on lui dit.

## Deux parties

- Le **moteur** est un service root. Il valide chaque valeur, écrit les réglages du système et crée le compte.
- Le **greeter** est l'écran de connexion en mode assistant. Il n'a aucun privilège et ne fait que demander au moteur. Le moteur valide de nouveau chaque champ que le greeter envoie.

## Quand un assistant peut exister

Root décide, au démarrage, si la machine est armée. Toutes ces conditions doivent être remplies :

1. Le système n'est pas l'ISO live.
2. Le marqueur de fin `/etc/hyprnux/.first-boot-done` est absent.
3. Il n'y a aucun compte humain, ou exactement un qui attend son mot de passe : celui que nomme l'état propre du moteur, quand cet état dit que le mot de passe reste à venir, et dont le mot de passe est verrouillé (il commence par `!` ou `*`) ou n'a pas encore d'entrée dans `/etc/shadow`. Un champ de mot de passe vide ferme la porte.
4. Le fichier d'état du moteur `/var/lib/hyprnux-firstboot/state.json` est absent, ou lisible et cohérent.

Toute erreur ou tout doute signifie que la machine n'est pas armée. Root vérifie les quatre conditions une seule fois, au démarrage, avant de créer le fichier drapeau `/run/hyprnux-firstboot/armed` ; avant chaque requête, `status` compris, le moteur vérifie seulement que le drapeau est un fichier ordinaire, non un lien, et que l'état enregistré n'est pas `done` (entre-temps, seul root peut changer les conditions 1 et 3) ; une requête qui arrive alors que le drapeau manque ou que l'état est `done` reçoit `already-configured` et ne change rien.

## Le canal

Un socket unix, `/run/hyprnux-firstboot/wizard.sock`, appartenant à root, groupe `hyprnux-greeter`, mode 0660, dans un répertoire appartenant à root. Le moteur vérifie l'identifiant d'utilisateur du pair à chaque connexion, sert un client à la fois et déconnecte un client resté inactif pendant 60 secondes. Le protocole est un objet JSON par ligne, tiré d'un ensemble fermé d'opérations ; le format est dans `wire-protocol.md`, à côté de cette page.

## Ce qu'il peut écrire

Seulement ceci, chaque fois par un programme système fixe, appelé par son chemin absolu, avec une liste d'arguments, un environnement vidé et sans shell :

| Réglage | Programme |
|---------|-----------|
| Langue | `localectl`, `locale-gen` |
| Clavier | `localectl` (la disposition, puis sa table de touches pour la console) ; `systemctl start` de `hyprnux-login-render.service`, qui refait le rendu de l'écran de connexion |
| Fuseau horaire | `timedatectl` |
| Nom de l'ordinateur | `hostnamectl` |
| Premier compte | `useradd`, `userdel` (seulement pour le compte qu'il a créé), `faillock` (cet utilisateur seulement) |
| Phrase secrète du disque | `cryptsetup`, `dracut` |
| Finalisation | `systemctl stop` du socket propre au moteur, `hyprnux-firstboot.socket` |

En plus de ces programmes, le moteur publie lui-même `/etc/locale.gen`, lu avec une taille bornée et écrit en entier dans son répertoire appartenant à root, seulement quand la locale doit être activée, et renomme une nouvelle image initramfs, construite par `dracut` à côté de l'image en service dans `/boot` et vérifiée avec `lsinitrd`, par-dessus l'image en service. Il supprime aussi les fichiers de la clé de disque temporaire et la configuration d'image de démarrage qui les liste (listés plus bas). Son propre fichier d'état, son drapeau et son marqueur de fin sont listés plus bas.

Trois autres programmes ne font que lire et n'écrivent rien : `getent` et `userdbctl` listent les comptes, et `lsinitrd` lit les images de démarrage pour vérifier qu'aucune ne contient encore la clé de disque temporaire.

`dracut` et `lsinitrd` viennent d'une dépendance optionnelle du paquet, présente sur tout système installé par l'ISO. Quand l'un des deux manque, l'étape de la phrase secrète du disque et `sync-initramfs` refusent avec le défaut `no-dracut` avant de rien changer : aucune clé n'est ajoutée, aucun fichier n'est lu ni supprimé et aucun programme ne tourne.

Aucune opération n'accepte un chemin, une commande, une liste de groupes ou un shell. Le compte est membre de `wheel` ; root reste verrouillé.

## L'initramfs après le premier démarrage

`hyprnux-firstboot sync-initramfs` est lancé en root par `hyprnux-initramfs.service` (démarré par une unité path sur `/etc/vconsole.conf`, ou au démarrage quand une mise à jour est restée inachevée) et par un hook pacman de ce paquet (`91-hyprnux-initramfs.hook`, qui passe après celui d'Arch). Il ne prend aucun argument et aucune entrée. Avant de regarder quoi que ce soit d'autre, il vérifie que le marqueur de fin est un fichier ordinaire appartenant à root et que le drapeau d'armement est absent sous toutes ses formes ; sinon il ne crée aucun fichier, n'écrit aucune ligne et ne lance aucun programme, ce qui rend le hook sûr dans `pacstrap`, dans `arch-chroot`, sur l'ISO live et sur une machine dont l'assistant n'est pas terminé.

Il prend ensuite un verrou exclusif sur le fichier `lock` de `/run/hyprnux-initramfs` (le répertoire appartient à root, en mode 0700, et est créé par la commande ; un répertoire qui a un autre propriétaire, un bit de permission pour le groupe ou pour les autres, ou qui est un lien, est refusé, ni réparé ni suivi ; le fichier est créé en mode 0600), écrit `/var/lib/hyprnux-firstboot/initramfs-stale`, fait porter à chaque image le fichier de la console (le même code et les mêmes programmes que l'étape du disque : `dracut`, `lsinitrd`), les compare de nouveau, refait le travail une fois si le fichier a bougé entre-temps, et supprime le marqueur. Le marqueur reste quand une exécution échoue ou est interrompue. Ses lignes contiennent un texte fixe, jamais une table de touches, un chemin, un nom de clé ni la sortie d'un programme.

Trois autres étapes root écrivent le même marqueur, avec les mêmes vérifications sur `/var/lib/hyprnux-firstboot` (à root, en mode 0700, créé s'il manque ; un répertoire avec un autre propriétaire, un bit de permission pour le groupe ou pour les autres, ou un lien est refusé, ni réparé ni suivi) et la même écriture (un fichier temporaire renommé par-dessus) : la fin de la configuration (`finish`), l'étape d'armement quand elle enregistre un compte terminé, et l'étape d'armement quand elle réécrit un marqueur de fin manquant. Chacune ne le fait que quand elle est sur le point d'écrire le marqueur de fin, sous le verrou de l'état plutôt que sous le verrou ci-dessus, et avant le marqueur de fin, si bien qu'une coupure peut laisser la marque sans le marqueur de fin, ce qui laisse cette commande inerte, mais jamais le marqueur de fin sans la marque. Une marque qui ne peut pas être écrite est signalée sans chemin et n'arrête rien.

Le hook d'Arch est laissé tel quel et passe en premier, donc une reconstruction par Arch est ramenée au fichier de la console par celui-ci. Le verrou sépare les exécutions de cette commande les unes des autres ; il n'arrête pas le `dracut` d'Arch.

## Le décalage de reprise

`hyprnux-firstboot sync-resume-offset` est lancé en root par `hyprnux-resume-offset.service` à chaque démarrage, sur une machine démarrée pour reprendre depuis son fichier swap sur btrfs et qui a la configuration de rEFInd là où l'installateur l'écrit ; sur toute autre, il ne fait rien. Il ne fait pas partie de l'assistant et ne prend de personne ni requête, ni chemin, ni valeur. Le seul programme qu'il lance est `btrfs inspect-internal map-swapfile -r /swap/swapfile`, par chemin absolu, avec une liste d'arguments, un environnement vidé, une limite de temps et sans shell, et sa réponse n'est utilisée que si elle compte de un à seize chiffres, le premier n'étant pas `0` : un `0` en tête serait lu par le noyau comme de l'octal ou de l'hexadécimal, donc elle est refusée, comme tout le reste. Ni une ligne d'un fichier de configuration ni la sortie d'un programme ne sont jamais mises dans une erreur ou dans le journal.

Il n'écrit que ceci : le `refind.conf` de rEFInd dans `EFI/refind/` de `/boot` (un disque entier) ou de `/efi` (l'ESP propre à la machine), sur un disque entier la copie `EFI/BOOT/refind.conf` aussi, et les fichiers à côté de chacun nommés `refind.conf.hyprnux-prev` et `refind.conf.hyprnux-new`. Rien d'autre n'est écrit, et rien n'est jamais écrit dans le noyau. Seuls ces fichiers sont lus : un fichier que nomme une ligne `include` de rEFInd n'est jamais suivi, ouvert ni écrit. Un fichier est refusé s'il n'est pas un fichier ordinaire, jamais un lien. Seuls les chiffres du mot `resume_offset=` dans les options des deux entrées intitulées exactement `Hyprnux` et `Hyprnux (fallback kernel)` peuvent changer, et seulement quand l'entrée demande de reprendre ; tout autre octet, toute autre entrée et tout autre fichier sont laissés tels quels, et aucun mot n'est jamais ajouté. Une configuration qui contient une ligne ouvrant une entrée sans `{`, ou une ligne qui commence par `}` et contient autre chose, est refusée en entier : rEFInd peut la lire autrement que le moteur.

Chaque fichier reste entier, ancien ou nouveau. Chaque fichier est lu et vérifié avant que quoi que ce soit soit écrit ; chaque fichier qui change est ensuite préparé, son ancien contenu dans `refind.conf.hyprnux-prev` et son nouveau contenu dans `refind.conf.hyprnux-new`, tous deux synchronisés sur le disque ; ce n'est qu'alors que l'un d'eux est renommé par-dessus son fichier, puis le fichier et son dossier sont synchronisés sur le disque. Un échec pendant la préparation supprime les nouveaux fichiers et ne change rien ; un échec ou une coupure entre les renommages laisse chaque fichier ancien ou nouveau. Une coupure au milieu d'un renommage sur FAT n'est pas couverte par « ancien ou nouveau » : l'entrée de répertoire peut être à moitié écrite, et `refind.conf.hyprnux-prev` contient alors l'ancien contenu.

Le bac à sable de l'unité laisse le système en lecture seule, sauf `/boot/EFI/refind`, `/boot/EFI/BOOT` et `/efi/EFI/refind`, et `/sys` et `/proc/sys` sont aussi en lecture seule (`ProtectKernelTunables=yes`). Son ensemble de capacités est `CAP_SYS_ADMIN` seul, dont la recherche dans l'arbre de `btrfs inspect-internal map-swapfile` a besoin, et elle ne peut ni créer d'espace de noms, ni définir une politique temps réel, ni rendre un fichier set-user-id.

Le seul danger est une image écrite à un décalage que l'entrée qui la reprendra ne porte pas. Le moteur ne communique donc jamais au noyau le nouveau décalage. Un noyau démarré par une entrée propre à l'utilisateur, une copie d'une entrée de l'installateur, un dossier rEFInd laissé en place ou une copie du chemin de repli garde le décalage avec lequel il a démarré, qui peut ne plus être celui du fichier : l'hibernation est alors refusée (systemd la signale comme non disponible, et le noyau ne trouve aucune zone de swap à ce décalage et n'écrit rien), et elle revient après le prochain démarrage par l'une des deux entrées qui ont été réécrites. Aucune entrée de l'utilisateur n'est jamais modifiée.

## Pourquoi c'est sûr avant qu'un compte existe

- La porte : un second assistant, un greeter relancé, une requête rejouée et un client en retard échouent tous à la porte une fois la machine configurée.
- Un seul compte : une machine qui en a déjà un n'en reçoit jamais un second de l'assistant.
- Chaque réglage du système est appliqué avant que le compte existe ; créer le compte est le dernier d'entre eux, et seuls la définition du mot de passe et `finish` suivent.
- Le mot de passe est envoyé une seule fois, conservé dans un tampon qui s'efface par mise à zéro, et n'atteint jamais une ligne de commande, l'environnement, un fichier, le journal ni un core dump. Les requêtes ne sont pas journalisées ; le journal reçoit des noms d'opérations, des codes de résultat, des chemins de fichiers et les messages d'erreur du système lui-même, jamais une valeur d'une requête.
- Le mot de passe est défini par PAM, par le service `hyprnux-firstboot-passwd` (`pam_pwquality` puis `pam_unix`), puis vérifié auprès du vrai service de connexion. Une vérification échouée supprime le compte qu'il a créé.

## La clé de disque temporaire

L'installateur ne demande jamais de phrase secrète pour le disque et la configuration d'installation n'en contient jamais. Il formate le volume racine avec une clé aléatoire, gardée dans un fichier réservé à root, et une configuration d'image de démarrage place ce fichier dans chaque image de démarrage, si bien que le premier démarrage ouvre le disque sans rien demander. Le swap est un fichier dans ce volume chiffré, donc il n'y a ni second volume ni seconde clé. L'assistant remplace cette clé par la phrase secrète que l'utilisateur choisit.

- L'écran de la phrase secrète est toujours affiché sur une nouvelle installation, et `create_account` est refusé avec `wrong-state` tant qu'il n'est pas terminé. Le moteur ne le saute que lorsque la machine n'a pas de disque chiffré, ou qu'aucun volume ne s'ouvre avec la clé temporaire de l'installateur (la clé a déjà été remplacée, ou son fichier a disparu). Il en décide lui-même sur le disque, avec le vrai `cryptsetup open --test-passphrase` sur le fichier de la clé, qu'il ne lance pas quand ce fichier est absent ; aucun drapeau et aucun marqueur n'en décide, et les octets de la clé n'atteignent jamais une ligne de commande.
- Les étapes, dans cet ordre. Chacune vérifie d'abord son propre effet, donc l'appel suivant termine ce qu'une coupure de courant a laissé inachevé : ajouter la phrase secrète sur le volume racine ; vérifier qu'elle l'ouvre ; retirer la clé temporaire de la configuration d'image de démarrage ; reconstruire les images de démarrage qui n'ont pas la disposition de clavier choisie ou qui contiennent encore la clé ; vérifier qu'aucune image ne contient encore la clé ; retirer l'emplacement de la clé ; vérifier que la clé n'ouvre plus le volume ; supprimer le fichier de la clé.
- L'emplacement de la clé n'est jamais retiré avant que la nouvelle phrase secrète ouvre tous les volumes et qu'aucune image de démarrage ne contienne la clé, donc un échec à n'importe quel moment laisse le disque encore ouvrable.
- Toute étape échouée est une erreur : l'assistant ne se termine pas, et une nouvelle tentative reprend.
- La machine n'est pas maintenue éveillée pendant ces étapes, et n'a pas besoin de l'être. Chaque image de démarrage est remplacée d'un seul coup, donc une mise en veille ou une coupure de courant laisse une image ancienne entière ou une image nouvelle entière, jamais la moitié d'une. La phrase secrète choisie est vérifiée sur le disque avant que l'emplacement de la clé temporaire soit retiré. Une étape interrompue est rejouée par l'appel suivant, chaque étape vérifiant d'abord son propre effet sur le disque, les fichiers de clé et les images de démarrage. Une machine qui hiberne est aussi protégée contre la perte du chemin du retour : une nouvelle image de démarrage sans le module `resume` est refusée et l'ancienne reste.

## État laissé en place

| Élément | Signification |
|---------|---------------|
| `/etc/hyprnux/.first-boot-done` | Le marqueur de fin. Il ferme la porte pour de bon. |
| `/var/lib/hyprnux-firstboot/state.json` | L'état du moteur : `fresh`, `pending-password`, `account-ready` ou `done`. Réservé à root. |
| `disk_probe` dans l'état | Le résultat du premier test de la clé temporaire par le moteur : elle a ouvert le disque, ou non. Un test qui n'a pas pu trancher n'est pas conservé ; il est relancé. Il fait que la phrase secrète est demandée de nouveau après un changement de clavier, quand la clé a déjà disparu et qu'un nouveau test dirait qu'elle n'ouvre pas. |
| `disk_progress` dans l'état | Le dernier groupe d'étapes du disque qui a réussi : la phrase secrète vérifiée, les images de démarrage propres, la clé temporaire retirée. Effacé quand l'étape de la phrase secrète est enregistrée comme terminée. |
| `/etc/cryptsetup-keys.d/<volume>.key` | La clé de disque temporaire, un fichier réservé à root par volume chiffré (l'installateur en laisse un, pour la racine), laissé par l'installateur. L'assistant supprime ceux des volumes qu'il a traités comme dernière étape du disque. Une coupure après le retrait de l'emplacement de la clé et avant la suppression laisse des fichiers qui n'ouvrent rien ; `finish` supprime ceux qui restent. |
| `/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf` | Place le fichier de clé dans chaque image de démarrage. Laissé par l'installateur ; l'assistant le supprime avant de reconstruire les images. |
| `/run/hyprnux-firstboot/armed` | Présent seulement tant que la machine est armée ; supprimé à la fin. |
| `refind.conf.hyprnux-prev` | Le contenu de la configuration de rEFInd avant le dernier changement du décalage de reprise, à côté du fichier (et à côté de la copie sous `EFI/BOOT` d'un disque entier). Il reste. |
| `refind.conf.hyprnux-new` | Le prochain contenu du fichier, préparé. Il peut rester après une coupure entre la préparation et le renommage ; l'exécution suivante l'écrase. |

Le marqueur ou un état `done`, l'un comme l'autre, ferme la porte. Réarmer est une étape manuelle de récupération, faite par root : supprimer le marqueur et l'état ne suffit pas sur une machine qui a son compte, qu'il faut supprimer aussi.

## Limites connues

Quiconque s'assoit devant l'écran d'une machine sans compte peut créer le premier. Le mot de passe reste dans la mémoire du greeter pendant les quelques secondes entre le dernier écran et la connexion. Une machine clonée pour plusieurs ordinateurs est réclamée par la première personne qui définit son mot de passe.

Tant que l'assistant n'a pas terminé l'étape du disque, la clé temporaire se trouve dans les images de démarrage, sur la partition de démarrage non chiffrée, donc toute personne qui détient le disque peut la lire. C'est accepté. Retirer l'emplacement de la clé y met fin : une copie d'une ancienne image de démarrage est alors inoffensive. Ajouter puis retirer des clés ne change pas la clé du volume. Quelqu'un qui aurait copié l'en-tête du disque et la clé temporaire pendant cette période pourrait encore ouvrir le disque ; seul un rechiffrement complet des volumes y remédie, et l'assistant n'en fait pas.

Une coupure de courant au milieu de l'étape de la phrase secrète, suivie d'une phrase secrète différente saisie à la tentative suivante, laisse la première phrase secrète valide dans un emplacement de clé qui lui est propre, à côté de la nouvelle. Les deux sont celles de la même personne, saisies à cet écran, donc personne d'autre n'y gagne rien, et le volume n'est pas moins sûr qu'avec un seul emplacement. La clé temporaire est retirée malgré tout.
