# Phase 0 demo: sign up, create a shop, roles enforced

What this shows: two people sign up; one creates a shop and adds the other as **staff**. Staff can view the shop but not rename it; a stranger can't even see it exists; logging out kills the session.

## Start everything

```powershell
docker compose -f deploy/compose.yaml --env-file .env --profile core up -d --wait
```

```powershell
cargo run -p api
```

Leave the API running and use a second PowerShell window for the walkthrough.

## Walkthrough (PowerShell)

Each person gets their own `-WebSession`, which keeps their login cookie, like separate browsers.

```powershell
$api = "http://127.0.0.1:8080"
function Send-Api($Method, $Path, $Session, $Body) {
    $params = @{ Method = $Method; Uri = "$api$Path"; WebSession = $Session; UseBasicParsing = $true }
    if ($Body) { $params.Body = ($Body | ConvertTo-Json); $params.ContentType = "application/json" }
    try {
        $r = Invoke-WebRequest @params
        $code = [int]$r.StatusCode; $content = $r.Content
    } catch {
        # 4xx/5xx responses arrive as errors; their JSON body is in ErrorDetails.
        $code = [int]$_.Exception.Response.StatusCode; $content = $_.ErrorDetails.Message
    }
    "{0} {1} -> {2} {3}" -f $Method, $Path, $code, $content
}
$owner = New-Object Microsoft.PowerShell.Commands.WebRequestSession
$staff = New-Object Microsoft.PowerShell.Commands.WebRequestSession
$stranger = New-Object Microsoft.PowerShell.Commands.WebRequestSession
$tag = Get-Random

# 1. Owner and staff sign up (201 each)
Send-Api POST /auth/signup $owner @{ email = "owner$tag@demo.mandi"; password = "correct horse" }
Send-Api POST /auth/signup $staff @{ email = "staff$tag@demo.mandi"; password = "correct horse" }
Send-Api POST /auth/signup $stranger @{ email = "stranger$tag@demo.mandi"; password = "correct horse" }

# 2. Owner creates a shop (201, role owner)
$shop = (Invoke-RestMethod -Method POST -Uri "$api/shops" -WebSession $owner -ContentType "application/json" -Body '{"name":"Sidhi Florals"}').id

# 3. Owner adds staff (201)
Send-Api POST "/shops/$shop/members" $owner @{ email = "staff$tag@demo.mandi"; role = "staff" }

# 4. Staff can view (200, role staff) ...
Send-Api GET "/shops/$shop" $staff
# ... but not rename (403 forbidden)
Send-Api PATCH "/shops/$shop" $staff @{ name = "Hijacked" }

# 5. A stranger gets 404, as if the shop didn't exist
Send-Api GET "/shops/$shop" $stranger

# 6. Staff logs out (204), and the old session no longer works (401)
Send-Api POST /auth/logout $staff
Send-Api GET /me $staff
```

Works in Windows PowerShell 5.1 and PowerShell 7.

## Expected status codes

| Step | Expected |
|---|---|
| 1 | `201` ×3 |
| 2 | shop id printed |
| 3 | `201` with `"role":"staff"` |
| 4 | `200` with `"role":"staff"`, then `403` `forbidden` |
| 5 | `404` `not_found` |
| 6 | `204`, then `401` `unauthorized` |

## Health

```powershell
Invoke-RestMethod http://127.0.0.1:8080/health
```

All three parts should say `ok`. Stop Redis (`docker compose -f deploy/compose.yaml stop redis`) and the same call returns 503 with `"redis":"down"` within about 2 seconds. Start it again with `docker compose -f deploy/compose.yaml --env-file .env --profile core up -d --wait`.
