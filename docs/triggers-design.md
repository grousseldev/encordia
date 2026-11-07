## Décisions

Les points que les diagrammes avaient fait apparaître sont tranchés dans la spec #387 et dans les ADR :

- **Occurrence reportée ou perdue, plusieurs occurrences d'un même Subject** : une occurrence `deferred` reste en attente et est retentée quand le Workflow qui la bloque quitte `running` et `waiting`, sauf une échéance cron, qui s'éteint ; un lancement consomme toutes les clés en attente du Subject avec les valeurs de la plus récente ; une fin de Workflow pendant une pause ou un needs review est enregistrée comme manquée et ne s'enchaîne pas ; un refus garde sa clé, avec un Firing par raison. Voir [ADR 0043](adr/0043-a-trigger-launches-workflows-through-occurrences-whose-keys-vibetrace-consumes.md).
- **Subject par défaut d'une fin de Workflow** : le Workflow terminé lui-même, donc deux specs donnent deux `feature-impl` en parallèle. Aucun champ `subject:` dans le fichier pour l'instant. Voir l'ADR 0043.
- **Noms des valeurs** : une seule syntaxe de marqueur, `a-z`, `0-9` et `-`, et les genres à valeurs dynamiques les déclarent dans `values`. Voir [ADR 0044](adr/0044-trigger-kinds-are-an-internal-extension-point-declared-under-one-when-key.md).
- **Nom de Workflow après substitution** : les caractères de contrôle deviennent des espaces et le nom est coupé à 100 caractères (règle de `validate_name`), jamais un refus.
- **Bloc d'occurrences d'un agent** (10c) : un bloc `occurrences` de lignes JSON dans les balises du livrable, comme le bloc `items` ; vibetrace ajoute au prompt la consigne du livrable, le format du bloc et les `values` déclarées, et une ligne sans une valeur déclarée est un échec de vérification, les autres lignes passant. Voir l'ADR 0044 et la spec #387.
