/*****************************************************************************
* Study    : XYZ-101
* Program  : formats.sas
* Purpose  : Study formats used by the ADaM and TLF programs
*****************************************************************************/

proc format;
  value trtfmt
    1 = "Placebo"
    2 = "XYZ 50 mg"
    3 = "XYZ 100 mg"
    4 = "Total";
  value $armcdn
    "PBO"    = "1"
    "XYZ50"  = "2"
    "XYZ100" = "3";
  value $sexf
    "F" = "Female"
    "M" = "Male"
    "U" = "Unknown";
  value agegrpf
    low -< 65  = "<65"
    65  - high = ">=65";
  value agegrpn
    low -< 65  = "1"
    65  - high = "2";
  value $racen
    "WHITE"                            = "1"
    "BLACK OR AFRICAN AMERICAN"        = "2"
    "ASIAN"                            = "3"
    "AMERICAN INDIAN OR ALASKA NATIVE" = "4"
    other                              = "5";
  value sevf
    1 = "Mild"
    2 = "Moderate"
    3 = "Severe";
  value $nrindf
    "LOW"    = "Low"
    "NORMAL" = "Normal"
    "HIGH"   = "High"
    " "      = "Missing";
run;
