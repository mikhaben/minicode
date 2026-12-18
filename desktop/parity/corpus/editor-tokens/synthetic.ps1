## Name of the folder to tidy, kept in a variable
$LogFolder = 'C:\Logs\Backup'

## Read the files older than a week
$OldFiles = Get-ChildItem -Path $LogFolder -Filter '*.log' | Where-Object { $_.LastWriteTime -lt (Get-Date).AddDays(-7) }

## Only act when something matched (gt)
if ($OldFiles.Count -gt 0) {
	## Tell the console how many files will go
	Write-Host "Removing $($OldFiles.Count) old log files"
	## Remove them
	$OldFiles | Remove-Item -Force
	## Count what is left afterwards
	$Remaining = (Get-ChildItem -Path $LogFolder).Count
	## Report the remaining number
	Write-Host $Remaining
} else { ## Nothing older than a week
	## Say so on the console
	Write-Host 'No old log files to remove.'
}
