# An example queue: copy it to tanda-<topic>.ps1 and change the batches. Settings (game folder, layer, exe) are in
# config.local.ps1. Try it dry first, it then only writes the run-bench commands it would run to the log:
#   $env:TANDAS_DRY = '1'; powershell -NoProfile -ExecutionPolicy Bypass -File tandas\tanda-ejemplo.ps1; Remove-Item Env:TANDAS_DRY
# then for real (nobody at the PC: the game is started, driven and closed for each run):
#   powershell -NoProfile -ExecutionPolicy Bypass -File tandas\tanda-ejemplo.ps1
# and read it:
#   powershell -File tandas\analizar-fotos.ps1             (the newest bench's screenshots)
#   python tandas\analizar-noche.py <the queue's log in <$Out>\logs>
. (Join-Path $PSScriptRoot 'comun.ps1')
Start-Log 'ejemplo'
if (-not (Test-Ready)) { exit 1 }

# A variant: 'name[@exe][=VAR=VALUE;VAR2=VALUE2]'. Three runs a variant, taken in turns (A B A B), so a drift over
# the night does not land on one of them.
if ($Layer -eq 'run') {
    # foxhound: the env file holds the usual switches; each variant changes one.
    Invoke-Batch 'copia' $PlanVram @(
        'back=VICTORY_WC_NO_BACK=0',
        'noback=VICTORY_WC_NO_BACK=1'
    ) 3
} else {
    # VIctory (victory play): F1 menu entries go inside each variant (VICTORY_MENU_*), common switches in $sets.
    $menu = 'VICTORY_MENU_CONSOLE=series-s;VICTORY_MENU_DLSS=quality;VICTORY_MENU_FRAMEGEN=0'
    Invoke-Batch 'room' $PlanVram @(
        "base=$menu",
        "room3g=VICTORY_CARD_ROOM_FOR_TARGETS_MB=3072;$menu"
    ) 3 '' @('VICTORY_SUBMIT_SPLIT=1')
}
Note 'ejemplo done'
