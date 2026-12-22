# Sends a signed, GitHub-shaped webhook to a relay, for trying a local one.
# Only the fields the relay reads are filled in.
#
#   tools/relay/send-webhook.ps1 -Secret dev-webhook-secret -RepoId 123 -Event issues -Number 3
#   tools/relay/send-webhook.ps1 -Secret dev-webhook-secret -RepoId 123 -Event workflow_run -RunId 42 -Sha <40 hex>
#   tools/relay/send-webhook.ps1 ... -BadSignature     # must be refused (401)
param(
  [string]$Url = "http://127.0.0.1:8787",
  [Parameter(Mandatory)][string]$Secret,
  [Parameter(Mandatory)][long]$RepoId,
  [string]$Event = "issues",
  [string]$Action = "edited",
  [long]$Number = 1,
  [long]$RunId = 1,
  [string]$Sha = ("0" * 40),
  [string]$Delivery = [guid]::NewGuid().ToString(),
  [switch]$BadSignature
)
$repo = @{ id = $RepoId }
$payload = switch ($Event) {
  "issues" { @{ action = $Action; repository = $repo; issue = @{ number = $Number } } }
  "issue_comment" { @{ action = $Action; repository = $repo; issue = @{ number = $Number } } }
  "pull_request" { @{ action = $Action; repository = $repo; pull_request = @{ number = $Number; head = @{ sha = $Sha } } } }
  "workflow_run" { @{ action = $Action; repository = $repo; workflow_run = @{ id = $RunId; head_sha = $Sha; pull_requests = @() } } }
  "push" { @{ repository = $repo; ref = "refs/heads/main" } }
  default { @{ action = $Action; repository = $repo } }
}
$body = $payload | ConvertTo-Json -Depth 6 -Compress
$bytes = [Text.Encoding]::UTF8.GetBytes($body)
$hmac = [Security.Cryptography.HMACSHA256]::new([Text.Encoding]::UTF8.GetBytes($Secret))
$signature = "sha256=" + (($hmac.ComputeHash($bytes) | ForEach-Object { $_.ToString("x2") }) -join "")
if ($BadSignature) { $signature = "sha256=" + ("0" * 64) }
$headers = @{
  "X-GitHub-Event" = $Event
  "X-GitHub-Delivery" = $Delivery
  "X-Hub-Signature-256" = $signature
}
try {
  $response = Invoke-WebRequest -Uri "$Url/webhooks/github" -Method Post -Body $bytes `
    -ContentType "application/json" -Headers $headers -UseBasicParsing
  "$Event $Delivery -> $($response.StatusCode)"
} catch {
  "$Event $Delivery -> $($_.Exception.Response.StatusCode.value__)"
}
