-- Generated from packages/core/src/database/migration/ for 20261007190000_azure_cli_external_credential. Do not edit.
UPDATE `credential`
        SET `value` = json_remove(json_set(`value`, '$.type', 'external'), '$.access', '$.refresh', '$.expires')
        WHERE `integration_id` = 'azure'
          AND json_extract(`value`, '$.type') = 'oauth'
          AND json_extract(`value`, '$.methodID') = 'azure-cli';
