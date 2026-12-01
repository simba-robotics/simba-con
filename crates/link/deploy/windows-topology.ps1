$ErrorActionPreference = 'Stop'
$adapter = Get-CimInstance Win32_NetworkAdapter -Filter 'InterfaceIndex = SIMBA_IFINDEX'
if (!$adapter -or !$adapter.NetEnabled) { exit }
if ($adapter.ServiceName -eq 'USB4P2PNetAdapter') { 'usb4'; exit }
$id = $adapter.PNPDeviceID
if (!$id.StartsWith('USB\', [System.StringComparison]::OrdinalIgnoreCase)) { exit }
if ($id -match '^USB\\VID_067B&PID_27A5[&\\]') { 'bridge'; exit }
if ($adapter.ServiceName -ne 'UsbNcm') { exit }
# Composite functions may have a generic bus description. Inspect only the
# function and its physical USB parent; never accept a sibling's product.
for ($depth = 0; $depth -lt 2 -and $id -like 'USB\VID_*'; $depth++) {
    $desc = Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_BusReportedDeviceDesc' -ErrorAction SilentlyContinue
    if ($desc.Data -ceq 'Simba Direct NCM') { 'gadget'; exit }
    $id = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_Parent').Data
}
